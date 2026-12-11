// IndexedDB, kept in memory for the life of the document (like
// `localStorage` in this engine: nothing is written to disk yet).
//
// Databases, object stores (key paths, key generators), indexes (unique,
// multiEntry), key ranges, cursors in all four directions, transactions that
// run their requests in order, commit on their own when no requests are left
// and roll back on abort, version upgrades with `upgradeneeded`.
// Simplifications: a transaction never becomes "inactive" (promise wrappers
// such as `idb` work), and a version change does not wait for other
// connections to close (it fires `versionchange` and `blocked`, then goes on).
(function () {
    if (typeof globalThis.indexedDB !== "undefined") return;

    const KEY = Symbol("internal");
    const fail = (name, message) => new DOMException(message, name);
    const later = (fn) => setTimeout(fn, 0);
    const clone = (value) => {
        try {
            return structuredClone(value);
        } catch (error) {
            throw fail("DataCloneError", `The object could not be cloned: ${error && error.message}`);
        }
    };

    // ------------------------------------------------------------------ keys
    // Order between types: number < date < string < binary < array.
    const keyRank = (key) => {
        if (typeof key === "number") return Number.isNaN(key) ? 0 : 1;
        if (key instanceof Date) return Number.isNaN(key.getTime()) ? 0 : 2;
        if (typeof key === "string") return 3;
        if (key instanceof ArrayBuffer || ArrayBuffer.isView(key)) return 4;
        if (Array.isArray(key)) return 5;
        return 0;
    };
    const bytesOf = (key) => (key instanceof ArrayBuffer ? new Uint8Array(key) : new Uint8Array(key.buffer, key.byteOffset, key.byteLength));
    // A valid key, copied (throws DataError otherwise).
    const toKey = (value, seen = new Set()) => {
        const rank = keyRank(value);
        if (rank === 0) throw fail("DataError", "The parameter is not a valid key.");
        if (rank === 2) return new Date(value.getTime());
        if (rank === 4) return bytesOf(value).slice().buffer;
        if (rank === 5) {
            if (seen.has(value)) throw fail("DataError", "The parameter is not a valid key.");
            seen.add(value);
            const out = [];
            for (let i = 0; i < value.length; i++) out.push(toKey(value[i], seen));
            seen.delete(value);
            return out;
        }
        return value;
    };
    const isKey = (value) => {
        try {
            toKey(value);
            return true;
        } catch {
            return false;
        }
    };
    const cmp = (a, b) => {
        const ra = keyRank(a), rb = keyRank(b);
        if (ra !== rb) return ra < rb ? -1 : 1;
        switch (ra) {
            case 1: return a === b ? 0 : a < b ? -1 : 1;
            case 2: return cmp(a.getTime(), b.getTime());
            case 3: return a === b ? 0 : a < b ? -1 : 1;
            case 4: {
                const x = bytesOf(a), y = bytesOf(b);
                for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
                return cmp(x.length, y.length);
            }
            case 5: {
                for (let i = 0; i < Math.min(a.length, b.length); i++) {
                    const c = cmp(a[i], b[i]);
                    if (c) return c;
                }
                return cmp(a.length, b.length);
            }
        }
        return 0;
    };

    // Key paths: "" (the value), "a.b", or an array of those.
    const validKeyPath = (path) => {
        const one = (p) => typeof p === "string" && (p === "" || p.split(".").every((part) => /^[\p{L}$_][\p{L}\p{N}$_]*$/u.test(part)));
        return Array.isArray(path) ? path.length > 0 && path.every((p) => one(p) && p !== "") : one(path);
    };
    const evaluatePath = (value, path) => {
        if (Array.isArray(path)) {
            const out = [];
            for (const p of path) {
                const v = evaluatePath(value, p);
                if (v === undefined) return undefined;
                out.push(v);
            }
            return out;
        }
        if (path === "") return value;
        let current = value;
        for (const part of path.split(".")) {
            if (current === null || current === undefined) return undefined;
            if (part === "length" && (typeof current === "string" || Array.isArray(current))) current = current.length;
            else if (typeof current !== "object" && typeof current !== "string") return undefined;
            else if (!(part in Object(current))) return undefined;
            else current = current[part];
        }
        return current;
    };
    const injectKey = (value, path, key) => {
        const parts = path.split(".");
        let current = value;
        for (const part of parts.slice(0, -1)) {
            if (current[part] === undefined) current[part] = {};
            current = current[part];
            if (typeof current !== "object" || current === null) throw fail("DataError", "Could not set the key on the value.");
        }
        current[parts[parts.length - 1]] = key;
    };

    class IDBKeyRange {
        constructor(key, lower, upper, lowerOpen, upperOpen) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            Object.defineProperties(this, {
                lower: { value: lower, enumerable: true },
                upper: { value: upper, enumerable: true },
                lowerOpen: { value: Boolean(lowerOpen), enumerable: true },
                upperOpen: { value: Boolean(upperOpen), enumerable: true },
            });
        }
        includes(key) {
            const k = toKey(key);
            if (this.lower !== undefined) {
                const c = cmp(k, this.lower);
                if (c < 0 || (c === 0 && this.lowerOpen)) return false;
            }
            if (this.upper !== undefined) {
                const c = cmp(k, this.upper);
                if (c > 0 || (c === 0 && this.upperOpen)) return false;
            }
            return true;
        }
        static only(value) {
            const k = toKey(value);
            return new IDBKeyRange(KEY, k, k, false, false);
        }
        static lowerBound(lower, open = false) { return new IDBKeyRange(KEY, toKey(lower), undefined, open, true); }
        static upperBound(upper, open = false) { return new IDBKeyRange(KEY, undefined, toKey(upper), true, open); }
        static bound(lower, upper, lowerOpen = false, upperOpen = false) {
            const l = toKey(lower), u = toKey(upper);
            const c = cmp(l, u);
            if (c > 0 || (c === 0 && (lowerOpen || upperOpen))) throw fail("DataError", "The lower key is greater than the upper key.");
            return new IDBKeyRange(KEY, l, u, lowerOpen, upperOpen);
        }
    }
    const ALL = new IDBKeyRange(KEY, undefined, undefined, true, true);
    const toRange = (query, required = false) => {
        if (query instanceof IDBKeyRange) return query;
        if (query === undefined || query === null) {
            if (required) throw fail("DataError", "No key or key range specified.");
            return ALL;
        }
        return IDBKeyRange.only(query);
    };

    class DOMStringList {
        constructor(names) {
            const list = [...names].sort();
            list.forEach((name, i) => { this[i] = name; });
            Object.defineProperty(this, "length", { value: list.length });
        }
        item(index) { return this[index] ?? null; }
        contains(name) { return Array.prototype.includes.call(this, String(name)); }
        *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this[i]; }
    }

    // ------------------------------------------------------------- data model
    // databases: name -> { name, version, stores: Map(name -> store) }
    // store: { name, keyPath, autoIncrement, current, records: [{ key, value }] (sorted), indexes: Map }
    const databases = new Map();
    const findIndex = (records, key) => {
        let lo = 0, hi = records.length;
        while (lo < hi) {
            const mid = (lo + hi) >> 1;
            if (cmp(records[mid].key, key) < 0) lo = mid + 1;
            else hi = mid;
        }
        return lo;
    };
    const recordAt = (store, key) => {
        const i = findIndex(store.records, key);
        return i < store.records.length && cmp(store.records[i].key, key) === 0 ? i : -1;
    };
    // Index entries, sorted by (key, primary key).
    const indexEntries = (store, index) => {
        const entries = [];
        for (const record of store.records) {
            const raw = evaluatePath(record.value, index.keyPath);
            if (raw === undefined) continue;
            if (index.multiEntry && Array.isArray(raw)) {
                const seen = [];
                for (const item of raw) {
                    if (!isKey(item)) continue;
                    const k = toKey(item);
                    if (seen.some((s) => cmp(s, k) === 0)) continue;
                    seen.push(k);
                    entries.push({ key: k, primaryKey: record.key, value: record.value });
                }
            } else if (isKey(raw)) {
                entries.push({ key: toKey(raw), primaryKey: record.key, value: record.value });
            }
        }
        entries.sort((a, b) => cmp(a.key, b.key) || cmp(a.primaryKey, b.primaryKey));
        return entries;
    };
    const storeEntries = (store) => store.records.map((r) => ({ key: r.key, primaryKey: r.key, value: r.value }));
    const inRange = (range, key) => range === ALL || range.includes(key);
    const snapshotStore = (store) => ({
        ...store,
        records: store.records.slice(),
        indexes: new Map([...store.indexes].map(([n, i]) => [n, { ...i }])),
    });

    // ------------------------------------------------------------- requests
    const fire = (target, type, init = {}) => {
        const event = new Event(type, { bubbles: Boolean(init.bubbles), cancelable: Boolean(init.cancelable) });
        target.dispatchEvent(event);
        return event;
    };
    class IDBRequest extends EventTarget {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            super();
            this._result = undefined;
            this._error = null;
            this._done = false;
            this.source = null;
            this.transaction = null;
            this.onsuccess = null;
            this.onerror = null;
        }
        get readyState() { return this._done ? "done" : "pending"; }
        get result() {
            if (!this._done) throw fail("InvalidStateError", "The request has not finished.");
            return this._result;
        }
        get error() {
            if (!this._done) throw fail("InvalidStateError", "The request has not finished.");
            return this._error;
        }
    }
    class IDBOpenDBRequest extends IDBRequest {
        constructor(key) {
            super(key);
            this.onupgradeneeded = null;
            this.onblocked = null;
        }
    }
    class IDBVersionChangeEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            Object.defineProperty(this, "oldVersion", { value: Number(init.oldVersion ?? 0), enumerable: true });
            Object.defineProperty(this, "newVersion", { value: init.newVersion === undefined ? null : init.newVersion, enumerable: true });
        }
    }

    // ---------------------------------------------------------- transactions
    const transactionsOf = new Map(); // database name -> live transactions, in creation order
    const overlaps = (a, b) => a.scope.some((name) => b.scope.includes(name));
    const canStart = (tx) => {
        for (const other of transactionsOf.get(tx.dbName) ?? []) {
            if (other === tx) return true;
            if (!other.finished && overlaps(other, tx) && (other.mode !== "readonly" || tx.mode !== "readonly")) return false;
        }
        return true;
    };
    const kick = (dbName) => {
        for (const tx of transactionsOf.get(dbName) ?? []) if (!tx.finished && !tx.scheduled) schedule(tx);
    };
    const schedule = (tx) => {
        if (tx.scheduled || tx.finished) return;
        tx.scheduled = true;
        later(() => {
            tx.scheduled = false;
            step(tx);
        });
    };
    const step = (tx) => {
        if (tx.finished) return;
        if (!canStart(tx)) return; // kicked again when the blocking one ends
        if (tx.queue.length > 0) {
            const { request, op } = tx.queue.shift();
            let failed = false;
            try {
                request._result = op();
                request._error = null;
            } catch (error) {
                failed = true;
                request._result = undefined;
                request._error = error;
            }
            request._done = true;
            if (!failed) {
                fire(request, "success");
            } else {
                const event = fire(request, "error", { bubbles: true, cancelable: true });
                if (!event.defaultPrevented) {
                    const txEvent = fire(tx.object, "error", { bubbles: true, cancelable: true });
                    if (!txEvent.defaultPrevented) fire(tx.connection, "error", { cancelable: true });
                    if (!event.defaultPrevented && !txEvent.defaultPrevented) abort(tx, request._error);
                }
            }
            schedule(tx);
            return;
        }
        // Nothing left: wait one more turn for requests made by the handlers.
        if (!tx.idle) {
            tx.idle = true;
            schedule(tx);
            return;
        }
        commit(tx);
    };
    const finish = (tx) => {
        tx.finished = true;
        const list = transactionsOf.get(tx.dbName);
        if (list) list.splice(list.indexOf(tx), 1);
        later(() => kick(tx.dbName));
    };
    const commit = (tx) => {
        if (tx.finished) return;
        finish(tx);
        fire(tx.object, "complete");
        if (tx.onFinish) tx.onFinish(null);
    };
    const abort = (tx, error) => {
        if (tx.finished) return;
        // Roll back what this transaction changed.
        const db = databases.get(tx.dbName);
        if (tx.snapshot && db) {
            if (tx.mode === "versionchange") {
                db.version = tx.snapshot.version;
                db.stores = tx.snapshot.stores;
            } else {
                for (const [name, store] of tx.snapshot.stores) db.stores.set(name, store);
            }
        }
        const abortError = fail("AbortError", "The transaction was aborted.");
        for (const { request } of tx.queue.splice(0)) {
            request._done = true;
            request._result = undefined;
            request._error = abortError;
            fire(request, "error", { bubbles: true, cancelable: true });
        }
        tx.error = error ?? null;
        finish(tx);
        fire(tx.object, "abort", { bubbles: true });
        if (tx.onFinish) tx.onFinish(error ?? abortError);
    };
    const enqueue = (tx, source, op) => {
        if (tx.finished) throw fail("TransactionInactiveError", "The transaction has finished.");
        const request = new IDBRequest(KEY);
        request.source = source;
        request.transaction = tx.object;
        tx.queue.push({ request, op });
        tx.idle = false;
        schedule(tx);
        return request;
    };
    // The store to write to. The first write of a transaction keeps the old
    // store object (for abort) and works on a copy; an upgrade already has a
    // snapshot of the whole database.
    const forWrite = (tx, storeName) => {
        if (tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
        const db = databases.get(tx.dbName);
        if (tx.mode !== "versionchange") {
            tx.snapshot ??= { stores: new Map() };
            if (!tx.snapshot.stores.has(storeName)) {
                const old = db.stores.get(storeName);
                tx.snapshot.stores.set(storeName, old);
                db.stores.set(storeName, snapshotStore(old));
            }
        }
        return db.stores.get(storeName);
    };

    class IDBTransaction extends EventTarget {
        constructor(key, tx) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            super();
            internals.set(this, tx);
            this.oncomplete = null;
            this.onerror = null;
            this.onabort = null;
            this._stores = new Map();
        }
        get db() { return internals.get(this).connection; }
        get mode() { return internals.get(this).mode; }
        get error() { return internals.get(this).error ?? null; }
        get durability() { return "default"; }
        get objectStoreNames() { return new DOMStringList(internals.get(this).scope); }
        objectStore(name) {
            const tx = internals.get(this);
            if (tx.finished) throw fail("InvalidStateError", "The transaction has finished.");
            name = String(name);
            if (!tx.scope.includes(name) || !databases.get(tx.dbName).stores.has(name)) {
                throw fail("NotFoundError", `No objectStore named ${name} in this transaction.`);
            }
            if (!this._stores.has(name)) this._stores.set(name, new IDBObjectStore(KEY, tx, name));
            return this._stores.get(name);
        }
        abort() {
            const tx = internals.get(this);
            if (tx.finished) throw fail("InvalidStateError", "The transaction has finished.");
            abort(tx, null);
        }
        commit() {
            const tx = internals.get(this);
            if (tx.finished) throw fail("InvalidStateError", "The transaction has finished.");
            tx.idle = true;
        }
    }
    const internals = new WeakMap();

    const newTransaction = (connection, scope, mode) => {
        const tx = {
            dbName: connection.name,
            connection,
            scope,
            mode,
            queue: [],
            finished: false,
            scheduled: false,
            idle: false,
            snapshot: null,
            error: null,
            onFinish: null,
        };
        tx.object = new IDBTransaction(KEY, tx);
        if (!transactionsOf.has(tx.dbName)) transactionsOf.set(tx.dbName, []);
        transactionsOf.get(tx.dbName).push(tx);
        schedule(tx);
        return tx;
    };

    // ----------------------------------------------------------- object stores
    const storeData = (tx, name) => {
        const store = databases.get(tx.dbName).stores.get(name);
        if (!store) throw fail("InvalidStateError", "The object store has been deleted.");
        return store;
    };
    const valuesIn = (entries, range, count, pick) => {
        const out = [];
        const max = count === undefined || count === 0 ? Infinity : Number(count) >>> 0;
        for (const entry of entries) {
            if (out.length >= max) break;
            if (inRange(range, entry.key)) out.push(pick(entry));
        }
        return out;
    };
    const keyCopy = (key) => toKey(key);

    class IDBObjectStore {
        constructor(key, tx, name) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            this._tx = tx;
            this._name = name;
            this._indexes = new Map();
        }
        get name() { return this._name; }
        set name(value) {
            if (this._tx.mode !== "versionchange") throw fail("InvalidStateError", "Not in a version change transaction.");
            const db = databases.get(this._tx.dbName);
            const newName = String(value);
            if (newName === this._name) return;
            if (db.stores.has(newName)) throw fail("ConstraintError", `An object store named ${newName} already exists.`);
            const store = db.stores.get(this._name);
            db.stores.delete(this._name);
            store.name = newName;
            db.stores.set(newName, store);
            this._tx.scope = this._tx.scope.map((n) => (n === this._name ? newName : n));
            this._name = newName;
        }
        get keyPath() { return clone(storeData(this._tx, this._name).keyPath); }
        get autoIncrement() { return storeData(this._tx, this._name).autoIncrement; }
        get indexNames() { return new DOMStringList(storeData(this._tx, this._name).indexes.keys()); }
        get transaction() { return this._tx.object; }

        _write(value, key, noOverwrite) {
            const tx = this._tx;
            if (tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
            const meta = storeData(tx, this._name);
            if (meta.keyPath !== null && key !== undefined) throw fail("DataError", "The object store uses in-line keys and the key parameter was provided.");
            if (meta.keyPath === null && !meta.autoIncrement && key === undefined) throw fail("DataError", "The object store uses out-of-line keys and has no key generator and the key parameter was not provided.");
            let givenKey = key === undefined ? undefined : toKey(key);
            const copy = clone(value);
            if (meta.keyPath !== null) {
                const inline = evaluatePath(copy, meta.keyPath);
                if (inline !== undefined) givenKey = toKey(inline);
                else if (!meta.autoIncrement) throw fail("DataError", "Evaluating the object store's key path did not yield a value.");
                else if (Array.isArray(meta.keyPath) || typeof copy !== "object" || copy === null) throw fail("DataError", "Could not set the key on the value.");
            }
            return enqueue(tx, this, () => {
                const store = forWrite(tx, this._name);
                let k = givenKey;
                if (k === undefined) {
                    if (store.current > 2 ** 53) throw fail("ConstraintError", "The key generator has reached its maximum.");
                    k = store.current++;
                    if (meta.keyPath !== null) injectKey(copy, meta.keyPath, k);
                } else if (store.autoIncrement && typeof k === "number" && k >= store.current) {
                    store.current = Math.floor(k) + 1;
                }
                const at = recordAt(store, k);
                if (at !== -1 && noOverwrite) throw fail("ConstraintError", "Key already exists in the object store.");
                for (const index of store.indexes.values()) {
                    if (!index.unique) continue;
                    const raw = evaluatePath(copy, index.keyPath);
                    if (raw === undefined) continue;
                    const keys = index.multiEntry && Array.isArray(raw) ? raw.filter(isKey) : isKey(raw) ? [raw] : [];
                    for (const entry of indexEntries(store, index)) {
                        if (cmp(entry.primaryKey, k) === 0) continue;
                        if (keys.some((ik) => cmp(toKey(ik), entry.key) === 0)) {
                            throw fail("ConstraintError", `Unable to add key to index '${index.name}': at least one key does not satisfy the uniqueness requirements.`);
                        }
                    }
                }
                if (at !== -1) store.records[at] = { key: k, value: copy };
                else store.records.splice(findIndex(store.records, k), 0, { key: k, value: copy });
                return keyCopy(k);
            });
        }
        put(value, key = undefined) { return this._write(value, key, false); }
        add(value, key = undefined) { return this._write(value, key, true); }
        delete(query) {
            const range = toRange(query, true);
            if (this._tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
            return enqueue(this._tx, this, () => {
                const store = forWrite(this._tx, this._name);
                store.records = store.records.filter((r) => !inRange(range, r.key));
                return undefined;
            });
        }
        clear() {
            if (this._tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
            return enqueue(this._tx, this, () => {
                forWrite(this._tx, this._name).records = [];
                return undefined;
            });
        }
        get(query) {
            const range = toRange(query, true);
            return enqueue(this._tx, this, () => {
                const record = storeData(this._tx, this._name).records.find((r) => inRange(range, r.key));
                return record ? clone(record.value) : undefined;
            });
        }
        getKey(query) {
            const range = toRange(query, true);
            return enqueue(this._tx, this, () => {
                const record = storeData(this._tx, this._name).records.find((r) => inRange(range, r.key));
                return record ? keyCopy(record.key) : undefined;
            });
        }
        getAll(query = undefined, count = undefined) {
            const range = toRange(query);
            return enqueue(this._tx, this, () => valuesIn(storeEntries(storeData(this._tx, this._name)), range, count, (e) => clone(e.value)));
        }
        getAllKeys(query = undefined, count = undefined) {
            const range = toRange(query);
            return enqueue(this._tx, this, () => valuesIn(storeEntries(storeData(this._tx, this._name)), range, count, (e) => keyCopy(e.key)));
        }
        count(query = undefined) {
            const range = toRange(query);
            return enqueue(this._tx, this, () => storeData(this._tx, this._name).records.filter((r) => inRange(range, r.key)).length);
        }
        openCursor(query = undefined, direction = "next") {
            return openCursor(this, this._tx, () => storeEntries(storeData(this._tx, this._name)), toRange(query), direction, true, this._name);
        }
        openKeyCursor(query = undefined, direction = "next") {
            return openCursor(this, this._tx, () => storeEntries(storeData(this._tx, this._name)), toRange(query), direction, false, this._name);
        }
        createIndex(name, keyPath, options = {}) {
            const tx = this._tx;
            if (tx.mode !== "versionchange") throw fail("InvalidStateError", "Not in a version change transaction.");
            const store = storeData(tx, this._name);
            name = String(name);
            if (store.indexes.has(name)) throw fail("ConstraintError", `An index named ${name} already exists.`);
            const path = Array.isArray(keyPath) ? keyPath.map(String) : String(keyPath);
            if (!validKeyPath(path)) throw fail("SyntaxError", "The keyPath argument contains an invalid key path.");
            const multiEntry = Boolean(options && options.multiEntry);
            if (multiEntry && Array.isArray(path)) throw fail("InvalidAccessError", "The keyPath argument was an array and the multiEntry option is true.");
            const index = { name, keyPath: path, unique: Boolean(options && options.unique), multiEntry };
            store.indexes.set(name, index);
            if (index.unique) {
                const entries = indexEntries(store, index);
                for (let i = 1; i < entries.length; i++) {
                    if (cmp(entries[i - 1].key, entries[i].key) === 0) {
                        later(() => abort(tx, fail("ConstraintError", `Index '${name}' is unique but existing data has duplicate keys.`)));
                        break;
                    }
                }
            }
            return this.index(name);
        }
        deleteIndex(name) {
            if (this._tx.mode !== "versionchange") throw fail("InvalidStateError", "Not in a version change transaction.");
            const store = storeData(this._tx, this._name);
            if (!store.indexes.delete(String(name))) throw fail("NotFoundError", `No index named ${name}.`);
            this._indexes.delete(String(name));
        }
        index(name) {
            name = String(name);
            if (this._tx.finished) throw fail("InvalidStateError", "The transaction has finished.");
            if (!storeData(this._tx, this._name).indexes.has(name)) throw fail("NotFoundError", `No index named ${name}.`);
            if (!this._indexes.has(name)) this._indexes.set(name, new IDBIndex(KEY, this, name));
            return this._indexes.get(name);
        }
    }

    class IDBIndex {
        constructor(key, store, name) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            this._store = store;
            this._name = name;
        }
        _meta() {
            const index = storeData(this._store._tx, this._store._name).indexes.get(this._name);
            if (!index) throw fail("InvalidStateError", "The index has been deleted.");
            return index;
        }
        _entries() { return indexEntries(storeData(this._store._tx, this._store._name), this._meta()); }
        get name() { return this._name; }
        get objectStore() { return this._store; }
        get keyPath() { return clone(this._meta().keyPath); }
        get unique() { return this._meta().unique; }
        get multiEntry() { return this._meta().multiEntry; }
        get(query) {
            const range = toRange(query, true);
            return enqueue(this._store._tx, this, () => {
                const entry = this._entries().find((e) => inRange(range, e.key));
                return entry ? clone(entry.value) : undefined;
            });
        }
        getKey(query) {
            const range = toRange(query, true);
            return enqueue(this._store._tx, this, () => {
                const entry = this._entries().find((e) => inRange(range, e.key));
                return entry ? keyCopy(entry.primaryKey) : undefined;
            });
        }
        getAll(query = undefined, count = undefined) {
            const range = toRange(query);
            return enqueue(this._store._tx, this, () => valuesIn(this._entries(), range, count, (e) => clone(e.value)));
        }
        getAllKeys(query = undefined, count = undefined) {
            const range = toRange(query);
            return enqueue(this._store._tx, this, () => valuesIn(this._entries(), range, count, (e) => keyCopy(e.primaryKey)));
        }
        count(query = undefined) {
            const range = toRange(query);
            return enqueue(this._store._tx, this, () => this._entries().filter((e) => inRange(range, e.key)).length);
        }
        openCursor(query = undefined, direction = "next") {
            return openCursor(this, this._store._tx, () => this._entries(), toRange(query), direction, true, this._store._name);
        }
        openKeyCursor(query = undefined, direction = "next") {
            return openCursor(this, this._store._tx, () => this._entries(), toRange(query), direction, false, this._store._name);
        }
    }

    // ---------------------------------------------------------------- cursors
    const directions = ["next", "nextunique", "prev", "prevunique"];
    // The entry after the cursor's position (by key, then primary key).
    const nextEntry = (cursor, targetKey, targetPrimary) => {
        const forward = cursor._direction.startsWith("next");
        const unique = cursor._direction.endsWith("unique");
        let entries = cursor._entries().filter((e) => inRange(cursor._range, e.key));
        if (!forward) entries = entries.reverse();
        if (unique && !forward) {
            // prevunique: the first (lowest primary key) entry of each key
            const firsts = [];
            for (const e of entries) {
                const last = firsts[firsts.length - 1];
                if (last && cmp(last.key, e.key) === 0) firsts[firsts.length - 1] = e;
                else firsts.push(e);
            }
            entries = firsts;
        }
        for (const e of entries) {
            if (cursor._position !== undefined) {
                const c = cmp(e.key, cursor._position) * (forward ? 1 : -1);
                if (c < 0) continue;
                if (c === 0) {
                    if (unique) continue;
                    const p = cmp(e.primaryKey, cursor._primaryPosition) * (forward ? 1 : -1);
                    if (p <= 0) continue;
                }
            }
            if (targetKey !== undefined) {
                const c = cmp(e.key, targetKey) * (forward ? 1 : -1);
                if (c < 0) continue;
                if (c === 0 && targetPrimary !== undefined && cmp(e.primaryKey, targetPrimary) * (forward ? 1 : -1) < 0) continue;
            }
            return e;
        }
        return null;
    };
    class IDBCursor {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
        }
        get source() { return this._source; }
        get direction() { return this._direction; }
        get key() { return this._current ? keyCopy(this._current.key) : undefined; }
        get primaryKey() { return this._current ? keyCopy(this._current.primaryKey) : undefined; }
        get request() { return this._request; }
        _move(count, targetKey, targetPrimary) {
            if (this._tx.finished) throw fail("TransactionInactiveError", "The transaction has finished.");
            if (this._gotValue === false) throw fail("InvalidStateError", "The cursor is being iterated or has iterated past its end.");
            this._gotValue = false;
            const request = this._request;
            request._done = false;
            this._tx.queue.push({
                request,
                op: () => {
                    let entry = null;
                    for (let i = 0; i < count; i++) {
                        entry = nextEntry(this, i === count - 1 ? targetKey : undefined, i === count - 1 ? targetPrimary : undefined);
                        if (!entry) break;
                        this._position = entry.key;
                        this._primaryPosition = entry.primaryKey;
                    }
                    this._current = entry;
                    if (!entry) return null;
                    this._gotValue = true;
                    return this;
                },
            });
            this._tx.idle = false;
            schedule(this._tx);
        }
        advance(count) {
            const n = Number(count);
            if (!Number.isInteger(n) || n <= 0) throw new TypeError("Failed to execute 'advance': A count argument with value 0 (zero) was supplied, must be greater than 0.");
            this._move(n);
        }
        continue(key = undefined) {
            const target = key === undefined ? undefined : toKey(key);
            if (target !== undefined && this._current) {
                const c = cmp(target, this._current.key) * (this._direction.startsWith("next") ? 1 : -1);
                if (c <= 0) throw fail("DataError", "The parameter is less than or equal to this cursor's position.");
            }
            this._move(1, target);
        }
        continuePrimaryKey(key, primaryKey) {
            this._move(1, toKey(key), toKey(primaryKey));
        }
        update(value) {
            if (this._tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
            if (!this._withValue || !this._current) throw fail("InvalidStateError", "The cursor is not pointing at a value.");
            const store = this._tx.object.objectStore(this._storeName);
            return store.keyPath === null ? store.put(value, this._current.primaryKey) : store.put(value);
        }
        delete() {
            if (this._tx.mode === "readonly") throw fail("ReadOnlyError", "The transaction is read-only.");
            if (!this._withValue || !this._current) throw fail("InvalidStateError", "The cursor is not pointing at a value.");
            return this._tx.object.objectStore(this._storeName).delete(this._current.primaryKey);
        }
    }
    class IDBCursorWithValue extends IDBCursor {
        get value() { return this._current ? this._current.valueCopy ??= clone(this._current.value) : undefined; }
    }
    const openCursor = (source, tx, entries, range, direction, withValue, storeName) => {
        direction = String(direction);
        if (!directions.includes(direction)) throw new TypeError(`Failed to execute 'openCursor': The provided value '${direction}' is not a valid enum value of type IDBCursorDirection.`);
        const cursor = new (withValue ? IDBCursorWithValue : IDBCursor)(KEY);
        Object.assign(cursor, {
            _source: source, _tx: tx, _entries: entries, _range: range, _direction: direction,
            _withValue: withValue, _storeName: storeName, _position: undefined, _primaryPosition: undefined,
            _current: null, _gotValue: true,
        });
        const request = enqueue(tx, source, () => null);
        cursor._request = request;
        // Replace the placeholder with the first step.
        tx.queue.pop();
        cursor._gotValue = true;
        cursor._move(1);
        return request;
    };

    // --------------------------------------------------------------- databases
    class IDBDatabase extends EventTarget {
        constructor(key, name, version) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
            super();
            this._name = name;
            this._version = version;
            this._closed = false;
            this._upgrade = null;
            this.onabort = null;
            this.onclose = null;
            this.onerror = null;
            this.onversionchange = null;
        }
        get name() { return this._name; }
        get version() { return this._version; }
        get objectStoreNames() {
            const db = databases.get(this._name);
            return new DOMStringList(db ? db.stores.keys() : []);
        }
        createObjectStore(name, options = {}) {
            const tx = this._upgrade;
            if (!tx || tx.finished) throw fail("InvalidStateError", "Not in a version change transaction.");
            name = String(name);
            const db = databases.get(this._name);
            if (db.stores.has(name)) throw fail("ConstraintError", `An object store named ${name} already exists.`);
            const keyPath = options && options.keyPath !== undefined && options.keyPath !== null
                ? (Array.isArray(options.keyPath) ? options.keyPath.map(String) : String(options.keyPath))
                : null;
            if (keyPath !== null && !validKeyPath(keyPath)) throw fail("SyntaxError", "The keyPath option is not a valid key path.");
            const autoIncrement = Boolean(options && options.autoIncrement);
            if (autoIncrement && (keyPath === "" || Array.isArray(keyPath))) throw fail("InvalidAccessError", "The autoIncrement option was set but the keyPath option was empty or an array.");
            db.stores.set(name, { name, keyPath, autoIncrement, current: 1, records: [], indexes: new Map() });
            if (!tx.scope.includes(name)) tx.scope.push(name);
            return tx.object.objectStore(name);
        }
        deleteObjectStore(name) {
            const tx = this._upgrade;
            if (!tx || tx.finished) throw fail("InvalidStateError", "Not in a version change transaction.");
            const db = databases.get(this._name);
            if (!db.stores.delete(String(name))) throw fail("NotFoundError", `No object store named ${name}.`);
            tx.object._stores.delete(String(name));
        }
        transaction(storeNames, mode = "readonly", options = undefined) {
            if (this._closed) throw fail("InvalidStateError", "The database connection is closing.");
            if (this._upgrade && !this._upgrade.finished) throw fail("InvalidStateError", "A version change transaction is running.");
            mode = String(mode);
            if (mode !== "readonly" && mode !== "readwrite") throw new TypeError(`Failed to execute 'transaction': The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`);
            const names = [...new Set(typeof storeNames === "string" ? [storeNames] : [...storeNames].map(String))];
            if (names.length === 0) throw fail("InvalidAccessError", "The storeNames parameter was empty.");
            const db = databases.get(this._name);
            for (const name of names) if (!db || !db.stores.has(name)) throw fail("NotFoundError", `One of the specified object stores was not found: ${name}.`);
            return newTransaction(this, names, mode).object;
        }
        close() {
            this._closed = true;
            connections.get(this._name)?.delete(this);
        }
    }
    const connections = new Map(); // name -> Set of open IDBDatabase

    const versionChange = (name, oldVersion, newVersion, except) => {
        for (const connection of [...(connections.get(name) ?? [])]) {
            if (connection === except || connection._closed) continue;
            connection.dispatchEvent(new IDBVersionChangeEvent("versionchange", { oldVersion, newVersion }));
        }
        return [...(connections.get(name) ?? [])].some((c) => c !== except && !c._closed);
    };

    class IDBFactory {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
        }
        open(name, version = undefined) {
            compatUse("indexedDB");
            if (name === undefined) throw new TypeError("Failed to execute 'open' on 'IDBFactory': 1 argument required, but only 0 present.");
            name = String(name);
            let requested;
            if (version !== undefined) {
                requested = Math.floor(Number(version));
                if (!(requested >= 1) || requested > Number.MAX_SAFE_INTEGER) {
                    throw new TypeError("Failed to execute 'open' on 'IDBFactory': The version provided must not be 0.");
                }
            }
            const request = new IDBOpenDBRequest(KEY);
            later(() => {
                let db = databases.get(name);
                const existed = Boolean(db);
                const oldVersion = db ? db.version : 0;
                const newVersion = requested ?? (db ? db.version : 1);
                if (newVersion < oldVersion) {
                    request._done = true;
                    request._error = fail("VersionError", `The requested version (${newVersion}) is less than the existing version (${oldVersion}).`);
                    fire(request, "error", { bubbles: true, cancelable: true });
                    return;
                }
                if (!db) {
                    db = { name, version: 0, stores: new Map() };
                    databases.set(name, db);
                }
                const connection = new IDBDatabase(KEY, name, newVersion);
                if (!connections.has(name)) connections.set(name, new Set());
                connections.get(name).add(connection);
                if (newVersion === oldVersion) {
                    request._done = true;
                    request._result = connection;
                    fire(request, "success");
                    return;
                }
                if (versionChange(name, oldVersion, newVersion, connection)) {
                    request.dispatchEvent(new IDBVersionChangeEvent("blocked", { oldVersion, newVersion }));
                }
                const tx = newTransaction(connection, [...db.stores.keys()], "versionchange");
                tx.snapshot = {
                    version: oldVersion,
                    stores: new Map([...db.stores].map(([n, s]) => [n, snapshotStore(s)])),
                };
                db.version = newVersion;
                connection._upgrade = tx;
                tx.onFinish = (error) => {
                    connection._upgrade = null;
                    request.transaction = null;
                    request._done = true;
                    if (error) {
                        connection.close();
                        if (!existed && databases.get(name)?.version === 0) databases.delete(name);
                        request._result = undefined;
                        request._error = fail("AbortError", "The version change transaction was aborted.");
                        fire(request, "error", { bubbles: true, cancelable: true });
                    } else {
                        request._result = connection;
                        fire(request, "success");
                    }
                };
                request._done = true;
                request._result = connection;
                request.transaction = tx.object;
                request.dispatchEvent(new IDBVersionChangeEvent("upgradeneeded", { oldVersion, newVersion }));
            });
            return request;
        }
        deleteDatabase(name) {
            name = String(name);
            const request = new IDBOpenDBRequest(KEY);
            later(() => {
                const db = databases.get(name);
                const oldVersion = db ? db.version : 0;
                if (db) {
                    if (versionChange(name, oldVersion, null)) request.dispatchEvent(new IDBVersionChangeEvent("blocked", { oldVersion, newVersion: null }));
                    for (const connection of connections.get(name) ?? []) connection._closed = true;
                    connections.delete(name);
                    databases.delete(name);
                }
                request._done = true;
                request._result = undefined;
                request.dispatchEvent(new IDBVersionChangeEvent("success", { oldVersion, newVersion: null }));
            });
            return request;
        }
        databases() {
            return Promise.resolve([...databases.values()].map((db) => ({ name: db.name, version: db.version })));
        }
        cmp(a, b) { return cmp(toKey(a), toKey(b)); }
    }

    Object.assign(globalThis, {
        indexedDB: new IDBFactory(KEY),
        IDBFactory,
        IDBDatabase,
        IDBTransaction,
        IDBObjectStore,
        IDBIndex,
        IDBCursor,
        IDBCursorWithValue,
        IDBKeyRange,
        IDBRequest,
        IDBOpenDBRequest,
        IDBVersionChangeEvent,
    });
    if (typeof globalThis.DOMStringList === "undefined") globalThis.DOMStringList = DOMStringList;
})();
