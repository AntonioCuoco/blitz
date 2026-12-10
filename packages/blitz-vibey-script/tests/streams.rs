//! Streams: ReadableStream, WritableStream, TransformStream, their use as
//! `Response` bodies, text and compression streams (`bootstrap/streams.js`).

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p id=p>x</p>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// Run `code` (which sets `window.out`, possibly later), then read `out`.
fn out(doc: &mut ScriptDocument, code: &str) -> String {
    doc.eval_value(&format!("window.out = undefined; {{ {code} }}")).unwrap_or_else(|e| panic!("{code}: {e}"));
    let value = doc.eval_value("String(window.out)").unwrap();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "{code}");
    value.trim_matches('"').to_string()
}

#[test]
fn readable_streams_queue_pull_and_iterate() {
    let mut d = doc();
    // Chunks enqueued at start, read with a reader.
    assert_eq!(
        out(&mut d, "const s = new ReadableStream({ start(c) { c.enqueue('a'); c.enqueue('b'); c.close() } }); \
                     const r = s.getReader(); const got = []; \
                     (async () => { for (;;) { const { value, done } = await r.read(); if (done) break; got.push(value) } out = got.join() + ' ' + s.locked })()"),
        "a,b true"
    );
    // Pulled on demand, with async iteration; pull respects the high-water mark.
    assert_eq!(
        out(&mut d, "let n = 0, pulls = 0; const s = new ReadableStream({ pull(c) { pulls++; if (n < 3) c.enqueue(++n); else c.close() } }, { highWaterMark: 1 }); \
                     (async () => { const got = []; for await (const x of s) got.push(x); out = got.join() + ' pulls=' + pulls })()"),
        "1,2,3 pulls=4"
    );
    assert_eq!(out(&mut d, "ReadableStream.from([1, 2, 3]).getReader().read().then(r => { out = r.value })"), "1");
    // Errors reach the reader; a locked stream cannot get a second reader.
    assert_eq!(
        out(&mut d, "const s = new ReadableStream({ start(c) { c.error(new Error('rotto')) } }); \
                     s.getReader().read().catch(e => { out = e.message + ' ' + (() => { try { s.getReader(); return 'no' } catch (e) { return e.name } })() })"),
        "rotto TypeError"
    );
    // tee: both branches see every chunk.
    assert_eq!(
        out(&mut d, "const [a, b] = ReadableStream.from(['x', 'y']).tee(); \
                     const all = (s) => new Response(s.pipeThrough(new TextEncoderStream())).text(); \
                     Promise.all([all(a), all(b)]).then(([x, y]) => { out = x + '|' + y })"),
        "xy|xy"
    );
}

#[test]
fn writable_and_transform_streams_pipe() {
    let mut d = doc();
    assert_eq!(
        out(&mut d, "const got = []; const sink = new WritableStream({ write(chunk) { got.push(chunk) }, close() { got.push('fine') } }); \
                     const upper = new TransformStream({ transform(chunk, c) { c.enqueue(chunk.toUpperCase()) }, flush(c) { c.enqueue('!') } }); \
                     ReadableStream.from(['ciao', 'mondo']).pipeThrough(upper).pipeTo(sink).then(() => { out = got.join(' ') })"),
        "CIAO MONDO ! fine"
    );
    // Backpressure: ready waits while the queue is full; a failing sink errors the writer.
    assert_eq!(
        out(&mut d, "const w = new WritableStream({ write() { return Promise.resolve() } }, new CountQueuingStrategy({ highWaterMark: 2 })).getWriter(); \
                     w.write(1); w.write(2); const size = w.desiredSize; w.close().then(() => { out = size + ' ' + w.desiredSize })"),
        "0 0"
    );
    assert_eq!(
        out(&mut d, "const w = new WritableStream({ write() { throw new Error('pieno') } }).getWriter(); \
                     w.write(1).catch(() => {}); w.closed.catch(e => { out = e.message })"),
        "pieno"
    );
}

#[test]
fn response_bodies_are_streams() {
    let mut d = doc();
    // `body` is the same stream each time and reading it uses the body.
    assert_eq!(
        out(&mut d, "const r = new Response('ciao'); const same = r.body === r.body; const before = r.bodyUsed; \
                     r.body.getReader().read().then(({ value }) => { out = [same, before, new TextDecoder().decode(value), r.bodyUsed].join() })"),
        "true,false,ciao,true"
    );
    // A stream as a body; clone() splits it.
    assert_eq!(
        out(&mut d, "const r = new Response(ReadableStream.from([new TextEncoder().encode('uno '), new TextEncoder().encode('due')])); \
                     const c = r.clone(); Promise.all([r.text(), c.text()]).then(([a, b]) => { out = a + '|' + b + '|' + r.bodyUsed })"),
        "uno due|uno due|true"
    );
    assert_eq!(out(&mut d, "new Blob(['dal blob']).stream().pipeThrough(new TextDecoderStream()).getReader().read().then(r => { out = r.value })"), "dal blob");
    // BYOB reader copies into the caller's buffer.
    assert_eq!(
        out(&mut d, "const r = new Response('abcdef').body.getReader({ mode: 'byob' }); \
                     r.read(new Uint8Array(4)).then(a => r.read(new Uint8Array(4)).then(b => { out = new TextDecoder().decode(a.value) + '|' + new TextDecoder().decode(b.value) }))"),
        "abcd|ef"
    );
}

#[test]
fn compression_streams_round_trip() {
    let mut d = doc();
    for format in ["gzip", "deflate", "deflate-raw"] {
        assert_eq!(
            out(&mut d, &format!("const text = 'Iris '.repeat(200); \
                 const zipped = new Response(new Blob([text]).stream().pipeThrough(new CompressionStream('{format}'))).arrayBuffer(); \
                 zipped.then(b => new Response(new Blob([b]).stream().pipeThrough(new DecompressionStream('{format}'))).text().then(t => {{ out = (t === text) + ' ' + (b.byteLength < 100) }}))")),
            "true true",
            "{format}"
        );
    }
    // Google Ads: a writer on CompressionStream, the readable side read by Response.
    assert_eq!(
        out(&mut d, "const b = new CompressionStream('gzip'); const done = new Response(b.readable).arrayBuffer(); const w = b.writable.getWriter(); \
                     w.ready.then(() => w.write(new TextEncoder().encode('config'))).then(() => w.close()).then(() => done).then(a => { const u = new Uint8Array(a); out = u[0].toString(16) + u[1].toString(16) })"),
        "1f8b"
    );
    // Bad input and bad formats fail like in browsers.
    assert_eq!(
        out(&mut d, "const s = new DecompressionStream('gzip'); const w = s.writable.getWriter(); w.write(new Uint8Array([1, 2, 3])).catch(() => {}); w.close().catch(e => { out = e.name })"),
        "TypeError"
    );
    assert_eq!(out(&mut d, "try { new CompressionStream('zip') } catch (e) { out = e.name }"), "TypeError");
}
