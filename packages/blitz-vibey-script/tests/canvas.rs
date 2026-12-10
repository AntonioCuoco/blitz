//! `<canvas>` 2D (`bootstrap/canvas.js` + `runtime/canvas.rs`): what is drawn
//! is read back with `getImageData`, and shows up in the element.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<canvas id=c width=100 height=50></canvas>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

fn eval(doc: &mut ScriptDocument, code: &str) -> String {
    let value = doc.eval_value(&format!("{{ {code} }}")).unwrap_or_else(|e| panic!("{code}: {e}"));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "{code}");
    value.trim_matches('"').to_string()
}

/// `px(x, y)`: the pixel as "r,g,b,a".
const PX: &str = "const ctx = c.getContext('2d'); const px = (x, y) => [...ctx.getImageData(x, y, 1, 1).data].join();";

#[test]
fn rectangles_colors_and_alpha() {
    let mut d = doc();
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.fillStyle = 'red'; ctx.fillRect(10, 10, 20, 20); [px(15, 15), px(5, 5), ctx.fillStyle].join(' ')")),
        "255,0,0,255 0,0,0,0 #ff0000"
    );
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.clearRect(12, 12, 4, 4); ctx.globalAlpha = 0.5; ctx.fillStyle = 'rgb(0 0 255)'; ctx.fillRect(40, 0, 10, 10); \
            ctx.fillStyle = 'nonsense'; [px(13, 13), px(45, 5), ctx.fillStyle].join(' ')")),
        "0,0,0,0 0,0,255,128 #0000ff"
    );
    // Colors: hex with alpha, hsl, named; serialization like browsers.
    assert_eq!(
        eval(&mut d, "const ctx = c.getContext('2d'); const out = []; for (const v of ['#0f08', 'hsl(120, 100%, 25%)', 'RebeccaPurple', 'rgba(1,2,3,0.25)']) { ctx.strokeStyle = v; out.push(ctx.strokeStyle) } out.join(' ')"),
        "rgba(0, 255, 0, 0.533) #008000 #663399 rgba(1, 2, 3, 0.25)"
    );
}

#[test]
fn paths_transforms_and_clips() {
    let mut d = doc();
    // A filled circle: inside red, corner of its box empty.
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.fillStyle = '#f00'; ctx.beginPath(); ctx.arc(25, 25, 20, 0, Math.PI * 2); ctx.fill(); \
            [px(25, 25), px(8, 8), ctx.isPointInPath(25, 25), ctx.isPointInPath(6, 6)].join(' ')")),
        "255,0,0,255 0,0,0,0 true false"
    );
    // Transforms move what is drawn; stroke width follows the scale.
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.clearRect(0, 0, 100, 50); ctx.translate(60, 10); ctx.scale(2, 2); ctx.fillStyle = 'lime'; ctx.fillRect(0, 0, 5, 5); \
            ctx.resetTransform(); ctx.strokeStyle = 'blue'; ctx.lineWidth = 4; ctx.beginPath(); ctx.moveTo(0, 45); ctx.lineTo(50, 45); ctx.stroke(); \
            [px(65, 15), px(71, 21), px(25, 44), px(25, 40), ctx.getTransform().a].join(' ')")),
        "0,255,0,255 0,0,0,0 0,0,255,255 0,0,0,0 1"
    );
    // A clip limits drawing until restore().
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.clearRect(0, 0, 100, 50); ctx.save(); ctx.beginPath(); ctx.rect(0, 0, 50, 50); ctx.clip(); ctx.fillStyle = 'red'; ctx.fillRect(0, 0, 100, 50); \
            ctx.restore(); const inside = px(25, 25), outside = px(75, 25); ctx.fillStyle = 'red'; ctx.fillRect(75, 25, 1, 1); [inside, outside, px(75, 25)].join(' ')")),
        "255,0,0,255 0,0,0,0 255,0,0,255"
    );
    // Path2D from SVG path data.
    assert_eq!(
        eval(&mut d, &format!("{PX} ctx.clearRect(0, 0, 100, 50); const p = new Path2D('M10 10 h 30 v 30 h -30 Z'); ctx.fillStyle = 'black'; ctx.fill(p); [px(20, 20), px(45, 20)].join(' ')")),
        "0,0,0,255 0,0,0,0"
    );
}

#[test]
fn gradients_patterns_and_images() {
    let mut d = doc();
    assert_eq!(
        eval(&mut d, &format!("{PX} const g = ctx.createLinearGradient(0, 0, 100, 0); g.addColorStop(0, 'red'); g.addColorStop(1, 'blue'); ctx.fillStyle = g; ctx.fillRect(0, 0, 100, 50); \
            const [l, , , ] = px(1, 25).split(',').map(Number); const [r, , b] = px(98, 25).split(',').map(Number); [l > 240, r < 15, b > 240].join()")),
        "true,true,true"
    );
    // drawImage from another canvas, scaled; putImageData/getImageData round trip.
    assert_eq!(
        eval(&mut d, &format!("{PX} const src = document.createElement('canvas'); src.width = 2; src.height = 2; const s = src.getContext('2d'); \
            const img = s.createImageData(2, 2); img.data.set([255,0,0,255, 0,255,0,255, 0,0,255,255, 255,255,255,255]); s.putImageData(img, 0, 0); \
            ctx.clearRect(0, 0, 100, 50); ctx.imageSmoothingEnabled = false; ctx.drawImage(src, 0, 0, 20, 20); \
            [px(5, 5), px(15, 5), px(5, 15), px(15, 15), [...s.getImageData(0, 0, 2, 2).data].slice(4, 8).join('-')].join(' ')")),
        "255,0,0,255 0,255,0,255 0,0,255,255 255,255,255,255 0-255-0-255"
    );
    // A repeating pattern.
    assert_eq!(
        eval(&mut d, &format!("{PX} const tile = document.createElement('canvas'); tile.width = 2; tile.height = 2; const t = tile.getContext('2d'); t.fillStyle = 'red'; t.fillRect(0, 0, 1, 2); \
            ctx.clearRect(0, 0, 100, 50); ctx.imageSmoothingEnabled = false; ctx.fillStyle = ctx.createPattern(tile, 'repeat'); ctx.fillRect(0, 0, 10, 10); [px(4, 4), px(5, 4)].join(' ')")),
        "255,0,0,255 0,0,0,0"
    );
}

#[test]
fn text_png_and_the_element() {
    let mut d = doc();
    // Text draws pixels where it should and measures wider for longer strings.
    assert_eq!(
        eval(&mut d, "const ctx = c.getContext('2d'); ctx.font = 'bold 30px sans-serif'; ctx.fillStyle = 'black'; ctx.textBaseline = 'top'; ctx.fillText('Iris', 2, 2); \
            const data = ctx.getImageData(0, 0, 100, 50).data; let inked = 0; for (let i = 3; i < data.length; i += 4) if (data[i] > 128) inked++; \
            const a = ctx.measureText('I').width, b = ctx.measureText('Iris Iris').width; [inked > 50, b > a * 3, ctx.font].join()"),
        "true,true,bold 30px sans-serif"
    );
    // toDataURL is a real PNG; setting width clears; other contexts are null.
    assert_eq!(
        eval(&mut d, "const url = c.toDataURL(); const ctx = c.getContext('2d'); ctx.fillRect(0, 0, 5, 5); c.width = 100; \
            [url.slice(0, 30), [...ctx.getImageData(1, 1, 1, 1).data].join(), String(c.getContext('webgl')), c.getContext('2d') === ctx].join(' ')"),
        "data:image/png;base64,iVBORw0K 0,0,0,0 null true"
    );
    // After an update the element shows the pixels: it holds a 100×50 image.
    d.eval_value("c.getContext('2d').fillRect(0, 0, 10, 10)").unwrap();
    d.poll(None);
    let inner = d.inner();
    let id = inner.query_selector("#c").unwrap().unwrap();
    let image = inner.get_node(id).unwrap().element_data().unwrap().raster_image_data().map(|i| (i.width, i.height, i.data.data()[3]));
    assert_eq!(image, Some((100, 50, 255)));
}

#[test]
fn offscreen_canvas_and_bitmaps() {
    let mut d = doc();
    assert_eq!(
        eval(&mut d, "const off = new OffscreenCanvas(4, 4); const o = off.getContext('2d'); o.fillStyle = 'red'; o.fillRect(0, 0, 4, 4); \
            const ctx = c.getContext('2d'); ctx.drawImage(off, 0, 0); [[...ctx.getImageData(1, 1, 1, 1).data].join(), o.canvas === off].join(' ')"),
        "255,0,0,255 true"
    );
}
