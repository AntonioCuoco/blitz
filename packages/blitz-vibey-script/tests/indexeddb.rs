//! IndexedDB (`bootstrap/indexeddb.js`): kept in memory, driven by timers.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p>x</p>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// Run `code`, then let timers run until it sets `window.out`.
fn out(doc: &mut ScriptDocument, code: &str) -> String {
    doc.eval_value(&format!("window.out = undefined; {{ {code} }}")).unwrap_or_else(|e| panic!("{code}: {e}"));
    for _ in 0..400 {
        if doc.eval_value("window.out !== undefined").unwrap() == "true" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        doc.poll(None);
    }
    let value = doc.eval_value("String(window.out)").unwrap();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "{code}");
    value.trim_matches('"').to_string()
}

/// Opens database `name` with a `notes` store (key path `id`, generated) and
/// an index on `tag`, then runs `body` with `db` in scope.
fn with_db(name: &str, body: &str) -> String {
    format!(
        "const open = indexedDB.open('{name}', 1); \
         open.onupgradeneeded = (e) => {{ const s = open.result.createObjectStore('notes', {{ keyPath: 'id', autoIncrement: true }}); s.createIndex('tag', 'tag'); s.createIndex('words', 'words', {{ multiEntry: true }}); }}; \
         open.onerror = () => {{ out = 'open failed: ' + open.error }}; \
         open.onsuccess = () => {{ const db = open.result; {body} }};"
    )
}

#[test]
fn stores_keep_values_and_generate_keys() {
    let mut d = doc();
    assert_eq!(
        out(&mut d, &with_db("a", "const tx = db.transaction('notes', 'readwrite'); const s = tx.objectStore('notes'); \
            s.add({ text: 'uno', tag: 'x' }); s.add({ text: 'due', tag: 'y' }); s.put({ id: 10, text: 'dieci', tag: 'x' }); s.add({ text: 'undici' }); \
            tx.oncomplete = () => { const r = db.transaction('notes').objectStore('notes').getAll(); \
              r.onsuccess = () => { out = r.result.map(v => v.id + ':' + v.text).join(' ') + ' v' + db.version + ' ' + [...db.objectStoreNames].join() } };")),
        "1:uno 2:due 10:dieci 11:undici v1 notes"
    );
    // Values are copies: changing the object read does not change the store.
    assert_eq!(
        out(&mut d, &with_db("a", "const s = db.transaction('notes').objectStore('notes'); const r = s.get(1); \
            r.onsuccess = () => { r.result.text = 'cambiato'; const again = s.get(1); again.onsuccess = () => { out = again.result.text } };")),
        "uno"
    );
}

#[test]
fn indexes_ranges_and_cursors() {
    let mut d = doc();
    let fill = "const s = db.transaction('notes', 'readwrite').objectStore('notes'); \
        ['b', 'a', 'c', 'a'].forEach((tag, i) => s.put({ id: i + 1, tag, words: ['w' + i, 'tutti'] }));";
    assert_eq!(
        out(&mut d, &with_db("b", &format!("{fill} s.transaction.oncomplete = () => {{ \
            const t = db.transaction('notes'); const i = t.objectStore('notes').index('tag'); \
            const all = i.getAllKeys('a'); const n = t.objectStore('notes').index('words').count('tutti'); \
            const range = t.objectStore('notes').getAllKeys(IDBKeyRange.bound(2, 4, false, true)); \
            const seen = []; i.openCursor(null, 'prevunique').onsuccess = (e) => {{ const c = e.target.result; if (c) {{ seen.push(c.key + c.primaryKey); c.continue() }} }}; \
            t.oncomplete = () => {{ out = [all.result.join(), n.result, range.result.join(), seen.join()].join(' | ') }} }};"))),
        "2,4 | 4 | 2,3 | c3,b1,a2"
    );
}

#[test]
fn errors_abort_and_roll_back() {
    let mut d = doc();
    // `add` on an existing key fails, the transaction aborts and undoes its writes.
    assert_eq!(
        out(&mut d, &with_db("c", "const tx = db.transaction('notes', 'readwrite'); const s = tx.objectStore('notes'); \
            s.put({ id: 1, text: 'prima' }); s.add({ id: 2 }); s.add({ id: 2 }).onerror = (e) => { window.first = 'err:' + e.target.error.name }; \
            tx.onabort = () => { const r = db.transaction('notes').objectStore('notes').count(); r.onsuccess = () => { out = first + ' abort:' + tx.error.name + ' count:' + r.result } };")),
        "err:ConstraintError abort:ConstraintError count:0"
    );
    // Read-only transactions refuse writes; bad keys are refused at once.
    assert_eq!(
        out(&mut d, &with_db("c", "const s = db.transaction('notes').objectStore('notes'); \
            const names = []; for (const f of [() => s.put({ id: 3 }), () => s.get({}), () => db.transaction('nessuno')]) { try { f() } catch (e) { names.push(e.name) } } out = names.join();")),
        "ReadOnlyError,DataError,NotFoundError"
    );
    // A lower version than the stored one is a VersionError.
    assert_eq!(
        out(&mut d, "const r = indexedDB.open('c2', 3); r.onsuccess = () => { r.result.close(); const low = indexedDB.open('c2', 2); low.onerror = () => { out = low.error.name } };"),
        "VersionError"
    );
}

#[test]
fn upgrades_keep_data_and_promise_wrappers_work() {
    let mut d = doc();
    // Version 2 adds a store; data of version 1 is still there.
    assert_eq!(
        out(&mut d, &with_db("d", "const s = db.transaction('notes', 'readwrite').objectStore('notes'); s.add({ text: 'resta' }); \
            s.transaction.oncomplete = () => { db.close(); const up = indexedDB.open('d', 2); \
              up.onupgradeneeded = (e) => { up.result.createObjectStore('altro'); window.first = 'upgrade ' + e.oldVersion + '->' + e.newVersion }; \
              up.onsuccess = () => { const r = up.result.transaction(['notes', 'altro']).objectStore('notes').get(1); r.onsuccess = () => { out = first + ' ' + r.result.text + ' ' + up.result.objectStoreNames.length } } };")),
        "upgrade 1->2 resta 2"
    );
    // The way `idb`-style wrappers use it: promises between requests of one transaction.
    assert_eq!(
        out(&mut d, &with_db("e", "const p = (r) => new Promise((ok, ko) => { r.onsuccess = () => ok(r.result); r.onerror = () => ko(r.error) }); \
            const tx = db.transaction('notes', 'readwrite'); const s = tx.objectStore('notes'); \
            (async () => { const k = await p(s.add({ text: 'a' })); await p(s.put({ id: k, text: 'b' })); const v = await p(s.get(k)); out = v.text + ' ' + (await indexedDB.databases()).map(d => d.name).join() })();")),
        "b d,e"
    );
    assert_eq!(out(&mut d, "out = indexedDB.cmp(1, 'a') + ' ' + indexedDB.cmp([1, 2], [1, 1]) + ' ' + indexedDB.cmp(new Date(5), 9)"), "-1 1 1");
}
