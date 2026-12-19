//! APIs that real sites rely on, found by Iris's `site-probe` on 22 sites.

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

fn eval(doc: &mut ScriptDocument, code: &str) -> String {
    let value = doc.eval_value(code).unwrap_or_else(|e| panic!("{code}: {e}"));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "{code}");
    value
}

#[test]
fn navigator_has_a_consistent_modern_identity() {
    let mut d = doc("<p>x</p>");
    let ua = eval(&mut d, "navigator.userAgent");
    assert!(ua.contains("Chrome/") && ua.contains("AppleWebKit"), "{ua}");
    assert_eq!(ua.trim_matches('"'), blitz_traits::identity::user_agent());
    assert_eq!(eval(&mut d, "navigator.platform.includes('') && typeof navigator.platform"), "\"string\"");
    assert_eq!(eval(&mut d, "navigator.vendor"), "\"Google Inc.\"");
    assert_eq!(eval(&mut d, "navigator.hardwareConcurrency > 0"), "true");
    assert_eq!(eval(&mut d, "navigator.userAgentData.brands[0].brand"), "\"Chromium\"");
    assert_eq!(eval(&mut d, "typeof navigator.sendBeacon('/x', 'y')"), "\"boolean\"");
    assert_eq!(eval(&mut d, "navigator.language"), "\"en-US\"");
    d.set_languages(&["it-IT", "it", "en"]);
    assert_eq!(eval(&mut d, "navigator.language + ' ' + navigator.languages.join()"), "\"it-IT it-IT,it,en\"");
    // react.dev: `window.navigator.platform.includes('Mac')`
    assert_eq!(eval(&mut d, "typeof window.navigator.platform.includes('Mac')"), "\"boolean\"");
}

#[test]
fn document_title_is_writable() {
    let mut d = doc("<html><head><title>uno</title></head><body></body></html>");
    assert_eq!(eval(&mut d, "(() => { 'use strict'; document.title = 'due'; return document.title })()"), "\"due\"");
    let mut d = doc("<p>senza titolo</p>");
    assert_eq!(eval(&mut d, "document.title = 'nuovo'; document.querySelector('title').textContent"), "\"nuovo\"");
}

#[test]
fn inert_documents_for_jquery_and_domparser() {
    let mut d = doc("<p id=p>x</p>");
    // What jQuery 3 runs while it starts (support.createHTMLDocument).
    assert_eq!(
        eval(&mut d, "(() => { const body = document.implementation.createHTMLDocument('').body; body.innerHTML = '<form></form><form></form>'; return body.childNodes.length })()"),
        "2"
    );
    // Scripts in parsed markup never run.
    eval(&mut d, "new DOMParser().parseFromString('<html><head><title>T</title></head><body><b>ciao</b><script>window.ran = 1</script></body></html>', 'text/html')");
    assert_eq!(eval(&mut d, "typeof window.ran"), "\"undefined\"");
    assert_eq!(
        eval(&mut d, "(() => { const p = new DOMParser().parseFromString('<html><head><title>T</title></head><body><b>ciao</b></body></html>', 'text/html'); return p.title + p.body.querySelector('b').textContent })()"),
        "\"Tciao\""
    );
    // The page is untouched.
    assert_eq!(eval(&mut d, "document.body.children.length"), "1");
}

#[test]
fn element_interfaces_answer_instanceof_truthfully() {
    let mut d = doc("<div id=d></div><input id=i><svg id=s><path id=p /></svg><form id=f></form>");
    assert_eq!(
        eval(&mut d, "[d instanceof HTMLDivElement, d instanceof HTMLInputElement, i instanceof HTMLInputElement, f instanceof HTMLFormElement, s instanceof SVGSVGElement, s instanceof SVGElement, p instanceof SVGPathElement, s instanceof HTMLElement, d instanceof Element].join()"),
        "\"true,false,true,true,true,true,true,true,true\""
    );
    assert_eq!(eval(&mut d, "typeof HTMLDialogElement + typeof HTMLTemplateElement.prototype + typeof FileList"), "\"functionobjectfunction\"");
    // DOMTokenList is iterable.
    assert_eq!(eval(&mut d, "d.className = 'a b c'; [...d.classList].join('-')"), "\"a-b-c\"");
}

#[test]
fn inserted_scripts_run_once_and_set_current_script() {
    let mut d = doc(
        "<p>x</p><script id=boot>window.seen = document.currentScript && document.currentScript.id</script>",
    );
    assert_eq!(eval(&mut d, "seen"), "\"boot\"");
    assert_eq!(eval(&mut d, "document.currentScript"), "null");
    d.eval(
        "const s = document.createElement('script'); s.id = 'later'; \
         s.textContent = \"window.inserted = (window.inserted || 0) + 1; window.cs = document.currentScript.id\"; \
         document.body.appendChild(s);",
    );
    assert_eq!(eval(&mut d, "inserted + ' ' + cs"), "\"1 later\"");
    // Moving it again does not run it again; innerHTML scripts never run.
    eval(&mut d, "document.body.prepend(document.getElementById('later'))");
    eval(&mut d, "document.body.insertAdjacentHTML('beforeend', '<script>window.fromHtml = 1</script>'); document.body.innerHTML += '<script>window.fromHtml = 1</script>'");
    assert_eq!(eval(&mut d, "inserted + ' ' + typeof fromHtml"), "\"1 undefined\"");
    // Data blocks are not executed.
    d.eval("const j = document.createElement('script'); j.type = 'application/ld+json'; j.textContent = 'window.json = 1'; document.body.append(j)");
    assert_eq!(eval(&mut d, "typeof json"), "\"undefined\"");
}

#[test]
fn performance_accepts_navigation_timing_names() {
    let mut d = doc("<p>x</p>");
    assert_eq!(eval(&mut d, "performance.measure('m', 'navigationStart').duration >= 0"), "true");
    assert_eq!(eval(&mut d, "performance.timing.domContentLoadedEventEnd > 0"), "true");
    assert_eq!(eval(&mut d, "performance.getEntriesByType('navigation')[0].type"), "\"navigate\"");
}

#[test]
fn modules_load_with_a_polyfilled_promise() {
    // Sites replace Promise with a polyfill; Boa's load_link_evaluate panicked.
    let mut d = doc(
        "<script>window.Promise = class extends Promise {}; Promise.prototype.then = function () { throw new Error('polyfill') }</script>\
         <script type=module>window.moduleRan = true</script>",
    );
    assert_eq!(d.eval_value("String(window.moduleRan)").unwrap(), "\"true\"");
}

#[test]
fn dom_objects_report_their_type_like_browsers() {
    // Vue's reactive() wraps "[object Object]" values in a Proxy; DOM methods
    // then fail on the Proxy. Browsers report the interface name instead.
    let mut d = doc("<div id=d></div><svg id=s></svg><x-card id=c></x-card>");
    assert_eq!(
        eval(&mut d, "[d, s, c, document.createTextNode('t'), document.createComment('c'), document.createDocumentFragment(), document, window, document.createElement('foo')].map(x => Object.prototype.toString.call(x)).join()"),
        "\"[object HTMLDivElement],[object SVGSVGElement],[object HTMLElement],[object Text],[object Comment],[object DocumentFragment],[object HTMLDocument],[object Window],[object HTMLUnknownElement]\""
    );
    assert_eq!(eval(&mut d, "[document.querySelectorAll('div') instanceof NodeList, document.body.children instanceof HTMLCollection, typeof NodeList.prototype.forEach, typeof DocumentType].join()"), "\"true,true,function,function\"");
}

#[test]
fn base_href_resolves_resources_but_not_location() {
    let dir = std::env::temp_dir().join(format!("blitz-base-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("assets").join("app.js"), "window.fromBase = 'ok'").unwrap();
    let page = url::Url::from_file_path(dir.join("sub").join("page.html")).unwrap();
    let base = url::Url::from_directory_path(&dir).unwrap();
    let html = format!("<head><base href=\"{base}\"></head><body><script src=\"assets/app.js\"></script></body>");
    let config = DocumentConfig { base_url: Some(page.to_string()), ..Default::default() };
    let mut d = ScriptDocument::from_html(&html, config);
    d.execute_scripts();
    assert_eq!(eval(&mut d, "window.fromBase"), "\"ok\"");
    assert!(eval(&mut d, "location.href").contains("page.html"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_maps_resolve_bare_specifiers() {
    let dir = std::env::temp_dir().join(format!("blitz-importmap-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("vendor").join("ui")).unwrap();
    std::fs::write(dir.join("vendor").join("lib.js"), "export const name = 'lib';").unwrap();
    std::fs::write(dir.join("vendor").join("ui").join("button.js"), "export const kind = 'button';").unwrap();
    let page = url::Url::from_file_path(dir.join("index.html")).unwrap();
    let html = r#"<script type="importmap">{"imports": {"lib": "./vendor/lib.js", "ui/": "./vendor/ui/"}}</script>
        <script type="module">import { name } from "lib"; import { kind } from "ui/button.js"; window.result = name + "+" + kind;</script>
        <script type="module">import "nonmapped"; window.never = 1;</script>"#;
    let config = DocumentConfig { base_url: Some(page.to_string()), ..Default::default() };
    let mut d = ScriptDocument::from_html(html, config);
    d.execute_scripts();
    let errors = d.take_js_errors();
    assert_eq!(d.eval_value("window.result").unwrap(), "\"lib+button\"");
    assert!(errors.iter().any(|e| e.contains("nonmapped") && e.contains("must start with")), "{errors:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn everyday_element_apis() {
    let mut d = doc(
        "<head><meta name=description content=vecchio></head><body><form id=f><label for=e>E</label><input id=e name=email type=email required>\
         <select id=s><option>a</option><option selected>b</option></select></form>\
         <dialog id=dl></dialog><video id=v></video><canvas id=c></canvas><img id=i width=40 height=30></body>",
    );
    assert_eq!(
        eval(&mut d, "const m = document.querySelector('meta'); m.content = 'nuovo'; m.getAttribute('content')"),
        "\"nuovo\""
    );
    assert_eq!(eval(&mut d, "[e.form === f, f.elements.length, f.elements.email === e, e.labels.length, document.querySelector('label').control === e].join()"), "\"true,2,true,1,true\"");
    assert_eq!(eval(&mut d, "[e.validity.valueMissing, e.checkValidity(), (e.value = 'x', e.validity.typeMismatch), (e.value = 'a@b.it', f.checkValidity())].join()"), "\"true,false,true,true\"");
    assert_eq!(eval(&mut d, "[s.selectedIndex, s.options.length, s.options[1].text, s.options[1].index, (s.selectedIndex = 0, s.value)].join()"), "\"1,2,b,1,a\"");
    assert_eq!(eval(&mut d, "dl.showModal(); const o = dl.open; dl.close('ok'); [o, dl.open, dl.returnValue].join()"), "\"true,false,ok\"");
    assert_eq!(eval(&mut d, "[v.paused, v.canPlayType('video/mp4') === '', String(c.getContext('2d')), i.naturalWidth, i.complete].join()"), "\"true,true,[object CanvasRenderingContext2D],40,true\"");
    d.eval("v.play().catch(e => { window.playError = e.name })");
    assert_eq!(eval(&mut d, "window.playError"), "\"NotSupportedError\"");
    // A template still gives its fragment.
    assert_eq!(eval(&mut d, "const t = document.createElement('template'); t.innerHTML = '<b>x</b>'; t.content.nodeType"), "11");
}

#[test]
fn text_comment_and_fragment_are_constructible() {
    let mut d = doc("<p id=p></p>");
    assert_eq!(
        eval(&mut d, "const t = new Text('ciao'), c = new Comment('n'), f = new DocumentFragment(); f.append(t, c); p.append(f); [t instanceof Text, t instanceof CharacterData, c instanceof Comment, f instanceof DocumentFragment, p instanceof Text, p.textContent, p.childNodes.length].join()"),
        "\"true,true,true,true,false,ciao,2\""
    );
    assert_eq!(eval(&mut d, "try { new Node() } catch (e) { e.message }"), "\"Failed to construct 'Node': Illegal constructor\"");
}

#[test]
fn constructable_stylesheets() {
    let mut d = doc("<p id=p>x</p>");
    assert_eq!(
        eval(&mut d, "const s = new CSSStyleSheet(); s.insertRule('p { color: rgb(1, 2, 3) }'); [s instanceof CSSStyleSheet, s.cssRules.length, getComputedStyle(p).color].join()"),
        "\"true,1,rgb(0, 0, 0)\""
    );
    // Adopting it applies it; replaceSync rewrites it.
    assert_eq!(eval(&mut d, "document.adoptedStyleSheets = [s]; getComputedStyle(p).color"), "\"rgb(1, 2, 3)\"");
    assert_eq!(eval(&mut d, "s.replaceSync('p { color: rgb(4, 5, 6) }'); getComputedStyle(p).color"), "\"rgb(4, 5, 6)\"");
    assert_eq!(eval(&mut d, "document.adoptedStyleSheets = []; getComputedStyle(p).color"), "\"rgb(0, 0, 0)\"");
    // GitHub's selector check: an invalid selector throws.
    assert_eq!(eval(&mut d, "try { new CSSStyleSheet().insertRule(':::bad {}'); 'accepted' } catch (e) { 'rejected' }"), "\"rejected\"");
}


#[test]
fn element_prototypes_do_not_throw() {
    // Libraries inspect prototypes of custom element classes: reading their
    // members or their toString must not throw "this is not a DOM node".
    let mut d = doc("<p>x</p>");
    assert_eq!(
        eval(&mut d, "class XCard extends HTMLElement {}; [Object.prototype.toString.call(XCard.prototype), Object.prototype.toString.call(HTMLDivElement.prototype), XCard.prototype.form, XCard.prototype.validity, String(XCard.prototype.paused)].join()"),
        "\"[object XCard],[object HTMLDivElement],,,undefined\""
    );
    assert_eq!(
        eval(&mut d, "[HTMLFormElement.prototype instanceof HTMLFormElement, XCard.prototype instanceof HTMLDivElement, Text.prototype instanceof Text].join()"),
        "\"false,false,false\""
    );
    // GitHub's feature check.
    assert_eq!(eval(&mut d, "typeof HTMLFormElement.prototype.requestSubmit"), "\"function\"");
}

#[test]
fn template_inner_html_fills_its_content() {
    // Vue's insertStaticContent writes static SVG/markup into a template and
    // reads it back from template.content.
    let mut d = doc("<p id=p></p>");
    assert_eq!(
        eval(&mut d, "const t = document.createElement('template'); t.innerHTML = '<svg><path></path></svg><b>x</b>'; [t.childNodes.length, t.content.childNodes.length, t.content.firstChild.nodeName.toLowerCase(), t.innerHTML.endsWith('<b>x</b>')].join(' | ')"),
        "\"0 | 2 | svg | true\""
    );
    assert_eq!(eval(&mut d, "p.appendChild(t.content); p.querySelectorAll('path').length"), "1");
}

#[test]
fn platform_apis_found_missing_by_the_inventory() {
    let mut d = doc("<p id=p>uno <b>due</b> tre</p><script id=s>document.write('<i id=w>scritto</i><script>window.fromWrite = 1<' + '/script>')</script><div id=after></div>");
    // document.write during parsing: right after the script, and its scripts run.
    assert_eq!(eval(&mut d, "[s.nextElementSibling.id, typeof window.fromWrite].join()"), "\"w,number\"");
    // After loading it is ignored instead of wiping the page.
    assert_eq!(eval(&mut d, "document.write('<h1>via</h1>'); document.querySelectorAll('p').length"), "1");
    // Range
    assert_eq!(
        eval(&mut d, "const r = document.createRange(); r.selectNodeContents(p); const f = r.createContextualFragment('<u>x</u>'); [r.toString(), r.collapsed, f.firstChild.nodeName, typeof r.getBoundingClientRect().width].join('|')"),
        "\"uno due tre|false|U|number\""
    );
    // Blob URLs, SHA-256, captureStackTrace, Array.fromAsync, events
    d.eval("const u = URL.createObjectURL(new Blob(['ciao'])); fetch(u).then(r => r.text()).then(t => { window.blobText = t }); \
            crypto.subtle.digest('SHA-256', new TextEncoder().encode('abc')).then(b => { window.hash = [...new Uint8Array(b)].map(x => x.toString(16).padStart(2, '0')).join('') }); \
            Array.fromAsync([1, Promise.resolve(2)]).then(a => { window.arr = a.join() })");
    assert_eq!(eval(&mut d, "blobText + ' ' + arr"), "\"ciao 1,2\"");
    assert_eq!(eval(&mut d, "hash"), "\"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\"");
    assert_eq!(eval(&mut d, "const o = {}; Error.captureStackTrace(o); typeof o.stack"), "\"string\"");
    assert_eq!(eval(&mut d, "new TransitionEvent('transitionend', { propertyName: 'opacity' }).propertyName + typeof TouchEvent + typeof trustedTypes.createPolicy"), "\"opacityfunctionfunction\"");
}

#[test]
fn parent_element_stops_at_the_document() {
    // With nothing focused, activeElement is the body (Apple climbs from it).
    assert_eq!(eval(&mut doc("<p>x</p>"), "document.activeElement.nodeName"), "\"BODY\"");
    // Google climbs with `parentElement` calling `hasAttribute` until null.
    let mut d = doc("<div id=a><span id=b></span></div>");
    assert_eq!(
        eval(&mut d, "[document.documentElement.parentElement, document.documentElement.parentNode === document, b.parentElement.id].join('|')"),
        "\"|true|a\""
    );
    assert_eq!(
        eval(&mut d, "const f = document.createDocumentFragment(); const s = document.createElement('i'); f.append(s); String(s.parentElement) + ' ' + (s.parentNode === f)"),
        "\"null true\""
    );
    assert_eq!(
        eval(&mut d, "let c = b, n = 0; while (c) { c.hasAttribute('x'); c = c.parentElement; n++ } n"),
        "4"
    );
}

#[test]
fn scripts_load_from_blob_urls() {
    // Reddit loads a chunk this way.
    let mut d = doc("<p>x</p>");
    d.eval("const u = URL.createObjectURL(new Blob(['window.fromBlob = 42'], { type: 'text/javascript' })); \
            const s = document.createElement('script'); s.onload = () => { window.loaded = true }; s.src = u; document.head.append(s);");
    // An inserted external script is a task of its own, on the next poll
    blitz_dom::Document::poll(&mut d, None);
    assert_eq!(eval(&mut d, "[window.fromBlob, window.loaded, typeof __blitz_blob_bytes].join()"), "\"42,true,undefined\"");
}


#[test]
fn nested_arrow_functions_keep_this() {
    // Boa lost `this` two arrows deep (patched in vendor/boa_ast).
    let mut d = doc("<p id=p>x</p>");
    let cases = [
        "function H() { return [1].map(e => (() => this)())[0] }; H.call({k:1}).k",
        "function Q() { const o = () => () => () => this; return o()()() }; Q.call({k:1}).k",
        "class A { m() { let f; [1].forEach(e => { f = t => { const n = 1; return this } }); return f } }; new A().m()() instanceof A ? 1 : 0",
        "'use strict'; function S() { return (() => (() => this)())() }; S.call({k:1}).k",
        "function T() { return { x: () => [1].map(() => this)[0] } }; T.call({k:1}).x().k",
    ];
    let out: Vec<String> = cases.iter().map(|c| eval(&mut d, &format!("{{ {c} }}"))).collect();
    assert_eq!(out.join(" "), "1 1 1 1 1");
    // Corriere: a listener added inside forEach, in a class method.
    d.eval("class Tracker { constructor() { this.got = []; [window, p].forEach(target => { target.addEventListener('x', t => { this.push(t.type) }) }) } push(n) { this.got.push(n) } }            window.tt = new Tracker(); window.dispatchEvent(new Event('x')); p.dispatchEvent(new Event('x'));");
    assert_eq!(eval(&mut d, "tt.got.join()"), "\"x,x\"");
}

#[test]
fn attributes_are_live() {
    // React clears <html>/<head>/<body> with this loop; a snapshot made it endless.
    let mut d = doc("<div id=a class=x data-k=1 title=t></div>");
    assert_eq!(
        eval(&mut d, "const el = document.getElementById('a'); const l = el.attributes; const same = l === el.attributes; \
            let n = 0; while (l.length && n < 10) { el.removeAttributeNode(l[0]); n++ } \
            el.setAttribute('b', '2'); [same, n, l.length, l[0].name, l.item(0).ownerElement === el, l.b.value, [...l].length, Array.from(l).map(a => a.name).join()].join()"),
        "\"true,4,1,b,true,2,1,b\""
    );
}

#[test]
fn comments_keep_their_text() {
    // React's hydration markers live in comments: `<!--$-->`, `<!--/$-->`, `<!-- -->`.
    let mut d = doc("<div id=a><!--$-->ciao<!-- -->mondo<!--/$--></div>");
    assert_eq!(
        eval(&mut d, "const a = document.getElementById('a'); const c = document.createComment('x'); a.append(c); c.data += 'y'; \
            [[...a.childNodes].filter(n => n.nodeType === 8).map(n => n.data).join('|'), c.textContent, a.textContent, a.innerHTML].join(' ')"),
        "\"$| |/$|xy xy ciaomondo <!--$-->ciao<!-- -->mondo<!--/$--><!--xy-->\""
    );
}

#[test]
fn inserted_inline_scripts_run_at_once() {
    // Next.js's <Script> appends an inline script and the next effect uses what it set.
    let mut d = doc("<p>x</p>");
    assert_eq!(
        eval(&mut d, "const s = document.createElement('script'); s.innerHTML = 'window.subito = (window.subito || []); window.order = (window.order || \"\") + \"s\"'; \
            document.body.appendChild(s); window.order += 'a'; const f = document.createDocumentFragment(); const t = document.createElement('script'); t.text = 'window.order += \"f\"'; f.append(t); document.head.append(f); \
            const detached = document.createElement('div'); const u = document.createElement('script'); u.text = 'window.order += \"x\"'; detached.append(u); \
            [Array.isArray(window.subito), window.order, document.currentScript].join()"),
        "\"true,saf,\""
    );
}

#[test]
fn btoa_converts_its_argument() {
    let mut d = doc("<p>x</p>");
    assert_eq!(eval(&mut d, "[btoa(new Uint32Array([1, 2])) === btoa('1,2'), btoa(12), atob(btoa(null))].join()"), "\"true,MTI=,null\"");
}
