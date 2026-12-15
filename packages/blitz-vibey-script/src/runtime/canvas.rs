//! `<canvas>` 2D drawing: the pixels behind `CanvasRenderingContext2D`
//! (`bootstrap/canvas.js`).
//!
//! Each canvas with a 2D context owns a tiny-skia pixmap (premultiplied RGBA)
//! and a stack of clip masks (one per `save()`). The JavaScript side keeps
//! the drawing state (styles, transform, the current path, already in device
//! space) and calls the `__blitz_canvas_*` functions to draw. Paths and
//! paints arrive as `Float64Array` buffers:
//!
//! - path: `0 x y` move, `1 x y` line, `2 cx cy x y` quad, `3 c1x c1y c2x c2y x y` cubic, `4` close;
//! - paint: `0 r g b a` color, `1 x0 y0 x1 y1 <6 transform> n <n × offset r g b a>` linear,
//!   `2 x0 y0 r0 x1 y1 r1 <transform> n <stops>` radial, `3 angle x y <transform> n <stops>` conic,
//!   `4 repeatX repeatY <transform> smoothing` pattern (its image is a separate argument).
//!
//! Drawing only marks the canvas dirty; [`flush`] copies the pixels into the
//! element (as an image, which Blitz lays out and paints like an `<img>`)
//! once per update of the document.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use blitz_dom::NodeId;
use blitz_dom::node::{ImageData, RasterImageData};
use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer};
use boa_engine::{Context, JsNativeError, JsResult, JsValue, js_string};
use tiny_skia as sk;

use crate::dom::{dom_ctx, node_id_of_value};
use crate::state::DomCtx;

/// Largest canvas side and area, in pixels. Bigger canvases get no pixels
/// (drawing does nothing), like browsers that cannot allocate them.
const MAX_SIDE: u32 = 16_384;
const MAX_AREA: u64 = 32 << 20;

#[derive(Default)]
pub(crate) struct Canvases {
    map: HashMap<NodeId, Canvas>,
    dirty: HashSet<NodeId>,
}

impl Canvases {
    /// How many canvases have pixels
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// How many bytes the pixels of all canvases take
    pub(crate) fn pixel_bytes(&self) -> usize {
        self.map
            .values()
            .filter_map(|canvas| canvas.pixmap.as_ref())
            .map(|pixmap| pixmap.data().len())
            .sum()
    }

    /// Drop the pixels of a node that no longer exists
    pub(crate) fn forget(&mut self, node: NodeId) {
        self.map.remove(&node);
        self.dirty.remove(&node);
    }
}

struct Canvas {
    pixmap: Option<sk::Pixmap>,
    /// The clip of each `save()` level; `None` means no clip. Shared
    /// between levels until one of them clips further.
    clips: Vec<Option<Rc<sk::Mask>>>,
}

impl Canvas {
    fn clip(&self) -> Option<&sk::Mask> {
        self.clips.last().and_then(|c| c.as_deref())
    }

    /// The pixels to draw on and the clip, borrowed together.
    fn parts(&mut self) -> (Option<&mut sk::Pixmap>, Option<&sk::Mask>) {
        (self.pixmap.as_mut(), self.clips.last().and_then(|c| c.as_deref()))
    }
}

// ------------------------------------------------------------------ arguments

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn number(args: &[JsValue], i: usize, context: &mut Context) -> JsResult<f64> {
    arg(args, i).to_number(context)
}

fn string(args: &[JsValue], i: usize, context: &mut Context) -> JsResult<String> {
    Ok(arg(args, i).to_string(context)?.to_std_string_lossy())
}

/// The numbers of a `Float64Array`'s buffer (an `ArrayBuffer` argument).
fn floats(args: &[JsValue], i: usize) -> JsResult<Vec<f64>> {
    let Some(object) = arg(args, i).as_object() else { return Ok(Vec::new()) };
    let buffer = JsArrayBuffer::from_object(object.clone())?;
    let data = buffer.data().map(|d| d.to_vec()).unwrap_or_default();
    Ok(data.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c)).collect())
}

fn bytes(args: &[JsValue], i: usize) -> JsResult<Option<Vec<u8>>> {
    let Some(object) = arg(args, i).as_object() else { return Ok(None) };
    let buffer = JsArrayBuffer::from_object(object.clone())?;
    Ok(Some(buffer.data().map(|d| d.to_vec()).unwrap_or_default()))
}

fn canvas_node(args: &[JsValue]) -> JsResult<NodeId> {
    node_id_of_value(&arg(args, 0)).ok_or_else(|| JsNativeError::typ().with_message("not a canvas").into())
}

fn transform(values: &[f64]) -> sk::Transform {
    match values {
        [a, b, c, d, e, f, ..] => sk::Transform::from_row(*a as f32, *b as f32, *c as f32, *d as f32, *e as f32, *f as f32),
        _ => sk::Transform::identity(),
    }
}

fn path(values: &[f64]) -> Option<sk::Path> {
    let mut builder = sk::PathBuilder::new();
    let mut i = 0;
    let at = |i: usize| values.get(i).copied().unwrap_or(0.0) as f32;
    while i < values.len() {
        match values[i] as i32 {
            0 => {
                builder.move_to(at(i + 1), at(i + 2));
                i += 3;
            }
            1 => {
                builder.line_to(at(i + 1), at(i + 2));
                i += 3;
            }
            2 => {
                builder.quad_to(at(i + 1), at(i + 2), at(i + 3), at(i + 4));
                i += 5;
            }
            3 => {
                builder.cubic_to(at(i + 1), at(i + 2), at(i + 3), at(i + 4), at(i + 5), at(i + 6));
                i += 7;
            }
            _ => {
                builder.close();
                i += 1;
            }
        }
    }
    builder.finish()
}

fn color(r: f64, g: f64, b: f64, a: f64) -> sk::Color {
    sk::Color::from_rgba8(r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn stops(values: &[f64]) -> Vec<sk::GradientStop> {
    let n = values.first().copied().unwrap_or(0.0) as usize;
    values[1..]
        .as_chunks::<5>()
        .0
        .iter()
        .take(n)
        .map(|s| sk::GradientStop::new(s[0] as f32, color(s[1], s[2], s[3], s[4])))
        .collect()
}

fn blend_mode(op: &str) -> sk::BlendMode {
    use sk::BlendMode::*;
    match op {
        "source-in" => SourceIn,
        "source-out" => SourceOut,
        "source-atop" => SourceAtop,
        "destination-over" => DestinationOver,
        "destination-in" => DestinationIn,
        "destination-out" => DestinationOut,
        "destination-atop" => DestinationAtop,
        "lighter" => Plus,
        "copy" => Source,
        "xor" => Xor,
        "multiply" => Multiply,
        "screen" => Screen,
        "overlay" => Overlay,
        "darken" => Darken,
        "lighten" => Lighten,
        "color-dodge" => ColorDodge,
        "color-burn" => ColorBurn,
        "hard-light" => HardLight,
        "soft-light" => SoftLight,
        "difference" => Difference,
        "exclusion" => Exclusion,
        "hue" => Hue,
        "saturation" => Saturation,
        "color" => Color,
        "luminosity" => Luminosity,
        "clear" => Clear,
        _ => SourceOver,
    }
}

// --------------------------------------------------------------------- images

/// The pixels of an image source: an `<img>` that has loaded, or another
/// canvas. `None` when it has nothing to draw.
fn source_pixmap(ctx: &DomCtx, value: &JsValue) -> Option<sk::Pixmap> {
    let node_id = node_id_of_value(value)?;
    if let Some(canvas) = ctx.state.borrow().canvases.map.get(&node_id) {
        return canvas.pixmap.clone();
    }
    let doc = ctx.doc.borrow();
    let image = doc.get_node(node_id)?.element_data()?.raster_image_data()?;
    pixmap_from_rgba(image.width, image.height, image.data.data())
}

/// A premultiplied pixmap from straight RGBA bytes.
fn pixmap_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<sk::Pixmap> {
    let mut pixmap = sk::Pixmap::new(width, height)?;
    if rgba.len() < pixmap.data().len() {
        return None;
    }
    for (pixel, src) in pixmap.pixels_mut().iter_mut().zip(rgba.as_chunks::<4>().0) {
        *pixel = sk::ColorU8::from_rgba(src[0], src[1], src[2], src[3]).premultiply();
    }
    Some(pixmap)
}

fn rgba_from_pixmap(pixmap: &sk::Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    out
}

/// The paint for a fill or stroke. A pattern borrows its image, so the
/// pixmap lives in `holder`.
fn make_paint<'a>(values: &[f64], alpha: f64, op: &str, holder: &'a Option<sk::Pixmap>) -> Option<sk::Paint<'a>> {
    let kind = values.first().copied().unwrap_or(0.0) as i32;
    let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
    let shader = match kind {
        0 => sk::Shader::SolidColor(color(v(1), v(2), v(3), v(4))),
        1 => sk::LinearGradient::new(
            sk::Point::from_xy(v(1) as f32, v(2) as f32),
            sk::Point::from_xy(v(3) as f32, v(4) as f32),
            stops(&values[11..]),
            sk::SpreadMode::Pad,
            transform(&values[5..11]),
        )?,
        2 => sk::RadialGradient::new(
            sk::Point::from_xy(v(1) as f32, v(2) as f32),
            v(3) as f32,
            sk::Point::from_xy(v(4) as f32, v(5) as f32),
            v(6) as f32,
            stops(&values[13..]),
            sk::SpreadMode::Pad,
            transform(&values[7..13]),
        )?,
        3 => {
            // Canvas conic gradients start at `angle` (radians, clockwise from
            // the x axis) and go round once.
            let t = transform(&values[4..10])
                .pre_translate(v(2) as f32, v(3) as f32)
                .pre_rotate(v(1).to_degrees() as f32);
            sk::SweepGradient::new(sk::Point::zero(), 0.0, 360.0, stops(&values[10..]), sk::SpreadMode::Pad, t)?
        }
        4 => {
            let pixmap = holder.as_ref()?;
            let (rx, ry) = (v(1) != 0.0, v(2) != 0.0);
            let quality = if v(9) != 0.0 { sk::FilterQuality::Bilinear } else { sk::FilterQuality::Nearest };
            // tiny-skia repeats on both axes or none; one-axis repetition
            // repeats both (close enough for the usual tiling patterns).
            let spread = if rx || ry { sk::SpreadMode::Repeat } else { sk::SpreadMode::Pad };
            sk::Pattern::new(pixmap.as_ref(), spread, quality, 1.0, transform(&values[3..9]))
        }
        _ => return None,
    };
    let mut paint = sk::Paint { shader, blend_mode: blend_mode(op), anti_alias: true, ..Default::default() };
    paint.shader.apply_opacity(alpha.clamp(0.0, 1.0) as f32);
    Some(paint)
}

// ------------------------------------------------------------------- natives

fn with_canvas<R>(ctx: &DomCtx, node: NodeId, f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
    let mut state = ctx.state.borrow_mut();
    let canvases = &mut state.canvases;
    let canvas = canvases.map.get_mut(&node)?;
    canvases.dirty.insert(node);
    Some(f(canvas))
}

/// `__blitz_canvas_init(canvas, width, height)`: a new, transparent bitmap
/// (setting `width`/`height` resets the canvas). False if it is too big.
pub(super) fn init(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let width = number(args, 1, context)?.max(0.0) as u32;
    let height = number(args, 2, context)?.max(0.0) as u32;
    let fits = width <= MAX_SIDE && height <= MAX_SIDE && u64::from(width) * u64::from(height) <= MAX_AREA;
    let pixmap = if fits { sk::Pixmap::new(width, height) } else { None };
    let ok = pixmap.is_some() || width == 0 || height == 0;
    let mut state = ctx.state.borrow_mut();
    state.canvases.map.insert(node, Canvas { pixmap, clips: vec![None] });
    state.canvases.dirty.insert(node);
    Ok(ok.into())
}

/// `__blitz_canvas_fill(canvas, path, evenOdd, paint, alpha, op, patternImage)`:
/// the path is in device space.
pub(super) fn fill(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let Some(path) = path(&floats(args, 1)?) else { return Ok(JsValue::undefined()) };
    let rule = if arg(args, 2).to_boolean() { sk::FillRule::EvenOdd } else { sk::FillRule::Winding };
    let paint_values = floats(args, 3)?;
    let alpha = number(args, 4, context)?;
    let op = string(args, 5, context)?;
    let pattern = if paint_values.first() == Some(&4.0) { source_pixmap(&ctx, &arg(args, 6)) } else { None };
    let Some(paint) = make_paint(&paint_values, alpha, &op, &pattern) else { return Ok(JsValue::undefined()) };
    with_canvas(&ctx, node, |canvas| {
        if let (Some(pixmap), clip) = canvas.parts() {
            pixmap.fill_path(&path, &paint, rule, sk::Transform::identity(), clip);
        }
    });
    Ok(JsValue::undefined())
}

fn stroke_style(values: &[f64]) -> sk::Stroke {
    let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
    let mut stroke = sk::Stroke {
        width: v(0) as f32,
        line_cap: match v(1) as i32 {
            1 => sk::LineCap::Round,
            2 => sk::LineCap::Square,
            _ => sk::LineCap::Butt,
        },
        line_join: match v(2) as i32 {
            1 => sk::LineJoin::Round,
            2 => sk::LineJoin::Bevel,
            _ => sk::LineJoin::Miter,
        },
        miter_limit: v(3) as f32,
        dash: None,
    };
    let dashes: Vec<f32> = values.get(5..).unwrap_or_default().iter().map(|d| *d as f32).collect();
    if !dashes.is_empty() {
        stroke.dash = sk::StrokeDash::new(dashes, v(4) as f32);
    }
    stroke
}

/// `__blitz_canvas_stroke(canvas, path, transform, stroke, paint, alpha, op, patternImage)`:
/// the path is in user space, stroked under `transform` (so the line width
/// scales with it, as in browsers).
pub(super) fn stroke(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let Some(path) = path(&floats(args, 1)?) else { return Ok(JsValue::undefined()) };
    let t = transform(&floats(args, 2)?);
    let stroke = stroke_style(&floats(args, 3)?);
    let paint_values = floats(args, 4)?;
    let alpha = number(args, 5, context)?;
    let op = string(args, 6, context)?;
    let pattern = if paint_values.first() == Some(&4.0) { source_pixmap(&ctx, &arg(args, 7)) } else { None };
    let Some(paint) = make_paint(&paint_values, alpha, &op, &pattern) else { return Ok(JsValue::undefined()) };
    with_canvas(&ctx, node, |canvas| {
        if let (Some(pixmap), clip) = canvas.parts() {
            pixmap.stroke_path(&path, &paint, &stroke, t, clip);
        }
    });
    Ok(JsValue::undefined())
}

/// `__blitz_canvas_clip(canvas, path, evenOdd)`: intersect the clip.
pub(super) fn clip(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let path = path(&floats(args, 1)?);
    let rule = if arg(args, 2).to_boolean() { sk::FillRule::EvenOdd } else { sk::FillRule::Winding };
    let _ = context;
    let mut state = ctx.state.borrow_mut();
    let Some(canvas) = state.canvases.map.get_mut(&node) else { return Ok(JsValue::undefined()) };
    let Some(pixmap) = canvas.pixmap.as_ref() else { return Ok(JsValue::undefined()) };
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut mask = match canvas.clip() {
        Some(mask) => mask.clone(),
        None => {
            let mut mask = sk::Mask::new(w, h).unwrap();
            mask.data_mut().fill(255);
            mask
        }
    };
    match path {
        Some(path) => mask.intersect_path(&path, rule, true, sk::Transform::identity()),
        None => mask.data_mut().fill(0),
    }
    if let Some(top) = canvas.clips.last_mut() {
        *top = Some(Rc::new(mask));
    }
    Ok(JsValue::undefined())
}

/// `__blitz_canvas_save(canvas)` / `__blitz_canvas_restore(canvas)`: the clip stack.
pub(super) fn save(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    if let Some(canvas) = ctx.state.borrow_mut().canvases.map.get_mut(&node) {
        let top = canvas.clips.last().cloned().flatten();
        canvas.clips.push(top);
    }
    Ok(JsValue::undefined())
}

pub(super) fn restore(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    if let Some(canvas) = ctx.state.borrow_mut().canvases.map.get_mut(&node) {
        if canvas.clips.len() > 1 {
            canvas.clips.pop();
        } else if arg(args, 1).to_boolean() {
            // `reset()`: no clip at all
            canvas.clips = vec![None];
        }
    }
    Ok(JsValue::undefined())
}

/// `__blitz_canvas_draw_image(canvas, image, rgba, width, height, params, alpha, op, smoothing)`:
/// `image` is an `<img>` or canvas element, or null with `rgba`/`width`/`height`
/// (ImageData, ImageBitmap); `params` is `sx sy sw sh dx dy dw dh` and the
/// current transform.
pub(super) fn draw_image(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let source = match bytes(args, 2)? {
        Some(rgba) => {
            let width = number(args, 3, context)? as u32;
            let height = number(args, 4, context)? as u32;
            pixmap_from_rgba(width, height, &rgba)
        }
        None => source_pixmap(&ctx, &arg(args, 1)),
    };
    let Some(source) = source else { return Ok(JsValue::undefined()) };
    let p = floats(args, 5)?;
    if p.len() < 14 {
        return Ok(JsValue::undefined());
    }
    let (sx, sy, sw, sh, dx, dy, dw, dh) = (p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]);
    if sw == 0.0 || sh == 0.0 || dw == 0.0 || dh == 0.0 {
        return Ok(JsValue::undefined());
    }
    let ctm = transform(&p[8..14]);
    let alpha = number(args, 6, context)?;
    let op = string(args, 7, context)?;
    let quality = if arg(args, 8).to_boolean() { sk::FilterQuality::Bilinear } else { sk::FilterQuality::Nearest };
    // The source rectangle mapped onto the destination rectangle.
    let image_transform = ctm
        .pre_translate(dx as f32, dy as f32)
        .pre_scale((dw / sw) as f32, (dh / sh) as f32)
        .pre_translate(-sx as f32, -sy as f32);
    let mut paint = sk::Paint {
        shader: sk::Pattern::new(source.as_ref(), sk::SpreadMode::Pad, quality, alpha.clamp(0.0, 1.0) as f32, image_transform),
        blend_mode: blend_mode(&op),
        anti_alias: true,
        ..Default::default()
    };
    paint.anti_alias = true;
    let Some(rect) = sk::Rect::from_xywh(dx.min(dx + dw) as f32, dy.min(dy + dh) as f32, dw.abs() as f32, dh.abs() as f32) else {
        return Ok(JsValue::undefined());
    };
    // Only the part of the source rectangle that exists is drawn.
    let src_visible = sk::Rect::from_ltrb(sx.max(0.0) as f32, sy.max(0.0) as f32, (sx + sw).min(source.width() as f64) as f32, (sy + sh).min(source.height() as f64) as f32);
    let rect = match src_visible {
        Some(visible) => {
            let to_dest = sk::Transform::from_translate(dx as f32, dy as f32)
                .pre_scale((dw / sw) as f32, (dh / sh) as f32)
                .pre_translate(-sx as f32, -sy as f32);
            visible.transform(to_dest).and_then(|r| r.intersect(&rect)).unwrap_or(rect)
        }
        None => return Ok(JsValue::undefined()),
    };
    with_canvas(&ctx, node, |canvas| {
        if let (Some(pixmap), clip) = canvas.parts() {
            pixmap.fill_rect(rect, &paint, ctm, clip);
        }
    });
    Ok(JsValue::undefined())
}

/// `__blitz_canvas_get_image_data(canvas, x, y, width, height)`: straight
/// RGBA bytes; pixels outside the canvas are transparent black.
pub(super) fn get_image_data(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let x = number(args, 1, context)?.floor() as i64;
    let y = number(args, 2, context)?.floor() as i64;
    let w = number(args, 3, context)?.max(0.0) as i64;
    let h = number(args, 4, context)?.max(0.0) as i64;
    if (w * h) as u64 > MAX_AREA {
        return Err(JsNativeError::range().with_message("Failed to execute 'getImageData': Out of memory").into());
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    {
        let state = ctx.state.borrow();
        if let Some(pixmap) = state.canvases.map.get(&node).and_then(|c| c.pixmap.as_ref()) {
            let (pw, ph) = (pixmap.width() as i64, pixmap.height() as i64);
            let pixels = pixmap.pixels();
            for row in 0..h {
                let py = y + row;
                if py < 0 || py >= ph {
                    continue;
                }
                for col in 0..w {
                    let px = x + col;
                    if px < 0 || px >= pw {
                        continue;
                    }
                    let c = pixels[(py * pw + px) as usize].demultiply();
                    let o = ((row * w + col) * 4) as usize;
                    out[o..o + 4].copy_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
                }
            }
        }
    }
    Ok(JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &out), context)?.into())
}

/// `__blitz_canvas_put_image_data(canvas, rgba, width, height, dx, dy, dirtyX, dirtyY, dirtyW, dirtyH)`:
/// copies pixels as they are (no transform, clip or compositing).
pub(super) fn put_image_data(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let rgba = bytes(args, 1)?.unwrap_or_default();
    let mut n = [0i64; 8];
    for (k, slot) in n.iter_mut().enumerate() {
        *slot = number(args, k + 2, context)?.floor() as i64;
    }
    let [w, h, dx, dy, mut rx, mut ry, mut rw, mut rh] = n;
    // Normalize the dirty rectangle and keep it inside the image.
    if rw < 0 {
        rx += rw;
        rw = -rw;
    }
    if rh < 0 {
        ry += rh;
        rh = -rh;
    }
    let (x0, y0) = (rx.max(0), ry.max(0));
    let (x1, y1) = ((rx + rw).min(w), (ry + rh).min(h));
    with_canvas(&ctx, node, |canvas| {
        let Some(pixmap) = canvas.pixmap.as_mut() else { return };
        let (pw, ph) = (pixmap.width() as i64, pixmap.height() as i64);
        let pixels = pixmap.pixels_mut();
        for sy in y0..y1 {
            let ty = dy + sy;
            if ty < 0 || ty >= ph {
                continue;
            }
            for sx in x0..x1 {
                let tx = dx + sx;
                if tx < 0 || tx >= pw {
                    continue;
                }
                let o = ((sy * w + sx) * 4) as usize;
                if o + 4 > rgba.len() {
                    continue;
                }
                pixels[(ty * pw + tx) as usize] = sk::ColorU8::from_rgba(rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]).premultiply();
            }
        }
    });
    Ok(JsValue::undefined())
}

/// `__blitz_canvas_png(canvas)`: the canvas as PNG bytes (null if it has no pixels).
pub(super) fn png(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let encoded = {
        let state = ctx.state.borrow();
        state.canvases.map.get(&node).and_then(|c| c.pixmap.as_ref()).and_then(|p| p.encode_png().ok())
    };
    match encoded {
        Some(png) => Ok(JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &png), context)?.into()),
        None => Ok(JsValue::null()),
    }
}

/// `__blitz_canvas_source_size(element)`: `[width, height]` of the pixels an
/// `<img>` or canvas would draw, or null if it has none (not loaded yet).
pub(super) fn source_size(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(node) = node_id_of_value(&arg(args, 0)) else { return Ok(JsValue::null()) };
    let size = {
        let state = ctx.state.borrow();
        match state.canvases.map.get(&node) {
            Some(canvas) => Some(canvas.pixmap.as_ref().map_or((0, 0), |p| (p.width(), p.height()))),
            None => {
                let doc = ctx.doc.borrow();
                doc.get_node(node).and_then(|n| n.element_data()).and_then(|e| e.raster_image_data()).map(|i| (i.width, i.height))
            }
        }
    };
    match size {
        Some((w, h)) => Ok(boa_engine::object::builtins::JsArray::from_iter([JsValue::from(w), JsValue::from(h)], context).into()),
        None => Ok(JsValue::null()),
    }
}

// ----------------------------------------------------------------------- text

/// A tiny-skia path from glyph outlines (font units are y-up).
struct Pen<'a> {
    builder: &'a mut sk::PathBuilder,
    x: f32,
    y: f32,
    skew: f32,
}

impl Pen<'_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x + y * self.skew, self.y - y)
    }
}

impl skrifa::outline::OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (cx0, cy0) = self.point(cx0, cy0);
        let (x, y) = self.point(x, y);
        self.builder.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (cx0, cy0) = self.point(cx0, cy0);
        let (cx1, cy1) = self.point(cx1, cy1);
        let (x, y) = self.point(x, y);
        self.builder.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

struct TextShape {
    path: Option<sk::Path>,
    width: f32,
    ascent: f32,
    descent: f32,
    /// Ink bounds: left, right, top (above the baseline), bottom.
    ink: [f32; 4],
}

/// Lay out one line of text (canvas text never wraps) and turn its glyphs
/// into a path, with the baseline at y = 0 and the start at x = 0.
fn shape_text(ctx: &DomCtx, text: &str, font: &JsValue, context: &mut Context) -> JsResult<TextShape> {
    let object = font.as_object().ok_or_else(|| JsNativeError::typ().with_message("font description expected"))?;
    let family = object.get(js_string!("family"), context)?.to_string(context)?.to_std_string_lossy();
    let size = object.get(js_string!("size"), context)?.to_number(context)? as f32;
    let weight = object.get(js_string!("weight"), context)?.to_number(context)? as f32;
    let italic = object.get(js_string!("italic"), context)?.to_boolean();
    let letter_spacing = object.get(js_string!("letterSpacing"), context)?.to_number(context)? as f32;

    let font_ctx = ctx.doc.borrow().font_ctx();
    let mut font_ctx = font_ctx.lock().unwrap_or_else(|e| e.into_inner());
    let mut layout_ctx: parley::LayoutContext<[u8; 4]> = parley::LayoutContext::new();
    let mut builder = layout_ctx.ranged_builder(&mut font_ctx, text, 1.0, false);
    builder.push_default(parley::StyleProperty::FontFamily(parley::FontFamily::Source(family.as_str().into())));
    builder.push_default(parley::StyleProperty::FontSize(size));
    builder.push_default(parley::StyleProperty::FontWeight(parley::FontWeight::new(weight)));
    if italic {
        builder.push_default(parley::StyleProperty::FontStyle(parley::FontStyle::Italic));
    }
    if letter_spacing != 0.0 {
        builder.push_default(parley::StyleProperty::LetterSpacing(letter_spacing));
    }
    let mut layout = builder.build(text);
    layout.break_all_lines(None);
    drop(font_ctx);

    let mut path_builder = sk::PathBuilder::new();
    let mut width = 0.0f32;
    let mut ascent = size * 0.8;
    let mut descent = size * 0.2;
    let mut first = true;
    for line in layout.lines() {
        let baseline = line.metrics().baseline;
        width = width.max(line.metrics().advance);
        for item in line.items() {
            let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item else { continue };
            let run = glyph_run.run();
            if first {
                ascent = run.font_metrics().ascent;
                descent = run.font_metrics().descent;
                first = false;
            }
            let font_data = run.font();
            let Ok(font_ref) = skrifa::FontRef::from_index(font_data.data.data(), font_data.index) else { continue };
            use skrifa::MetadataProvider;
            let outlines = font_ref.outline_glyphs();
            let coords: Vec<skrifa::instance::NormalizedCoord> =
                run.normalized_coords().iter().map(|c| skrifa::instance::NormalizedCoord::from_bits(c.to_bits())).collect();
            let location = skrifa::instance::LocationRef::new(&coords);
            let skew = run.synthesis().skew().map(|deg| deg.to_radians().tan()).unwrap_or(0.0);
            let font_size = run.font_size();
            for glyph in glyph_run.positioned_glyphs() {
                let Some(outline) = outlines.get(skrifa::GlyphId::new(glyph.id)) else { continue };
                let mut pen = Pen { builder: &mut path_builder, x: glyph.x, y: glyph.y - baseline, skew };
                let settings = skrifa::outline::DrawSettings::unhinted(skrifa::instance::Size::new(font_size), location);
                let _ = outline.draw(settings, &mut pen);
            }
        }
    }
    let path = path_builder.finish();
    let ink = path.as_ref().map_or([0.0; 4], |path| {
        let b = path.bounds();
        [b.left(), b.right(), -b.top(), b.bottom()]
    });
    Ok(TextShape { path, width, ascent, descent, ink })
}

/// `__blitz_canvas_measure_text(canvas, text, font)`:
/// `[width, ascent, descent, inkLeft, inkRight, inkAscent, inkDescent]`.
pub(super) fn measure_text(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let text = string(args, 1, context)?;
    let shape = shape_text(&ctx, &text, &arg(args, 2), context)?;
    let values = [shape.width, shape.ascent, shape.descent, -shape.ink[0], shape.ink[1], shape.ink[2], shape.ink[3]];
    Ok(boa_engine::object::builtins::JsArray::from_iter(values.into_iter().map(|v| JsValue::from(v as f64)), context).into())
}

/// `__blitz_canvas_text(canvas, text, font, params, stroke, paint, alpha, op, patternImage)`:
/// `params` is `x y alignOffsetFactor baselineKind maxWidth <transform> fill(1)/stroke(0)`.
pub(super) fn text(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node = canvas_node(args)?;
    let text = string(args, 1, context)?;
    let shape = shape_text(&ctx, &text, &arg(args, 2), context)?;
    let p = floats(args, 3)?;
    if p.len() < 12 {
        return Ok(JsValue::undefined());
    }
    let Some(glyphs) = shape.path else { return Ok(JsValue::undefined()) };
    let (x, y, align, baseline_kind, max_width) = (p[0] as f32, p[1] as f32, p[2] as f32, p[3] as i32, p[4]);
    let ctm = transform(&p[5..11]);
    let fill_mode = p[11] != 0.0;
    // The baseline's offset from y: alphabetic 0, top, hanging, middle, ideographic, bottom.
    let dy = match baseline_kind {
        1 => shape.ascent,
        2 => shape.ascent * 0.8,
        3 => (shape.ascent - shape.descent) / 2.0,
        4 | 5 => -shape.descent,
        _ => 0.0,
    };
    let squeeze = if max_width.is_finite() && max_width >= 0.0 && f64::from(shape.width) > max_width && shape.width > 0.0 {
        (max_width as f32) / shape.width
    } else {
        1.0
    };
    let place = ctm
        .pre_translate(x, y + dy)
        .pre_scale(squeeze, 1.0)
        .pre_translate(-align * shape.width, 0.0);
    let paint_values = floats(args, 5)?;
    let alpha = number(args, 6, context)?;
    let op = string(args, 7, context)?;
    let pattern = if paint_values.first() == Some(&4.0) { source_pixmap(&ctx, &arg(args, 8)) } else { None };
    let Some(paint) = make_paint(&paint_values, alpha, &op, &pattern) else { return Ok(JsValue::undefined()) };
    let stroke = stroke_style(&floats(args, 4)?);
    with_canvas(&ctx, node, |canvas| {
        let (Some(pixmap), clip) = canvas.parts() else { return };
        if fill_mode {
            // Gradients and patterns are in user space: map the glyphs to
            // device space, keep the paint's own transform.
            if let Some(device) = glyphs.clone().transform(place) {
                pixmap.fill_path(&device, &paint, sk::FillRule::Winding, sk::Transform::identity(), clip);
            }
        } else {
            pixmap.stroke_path(&glyphs, &paint, &stroke, place, clip);
        }
    });
    Ok(JsValue::undefined())
}

// ---------------------------------------------------------------------- flush

/// Copy the pixels of canvases drawn on since the last call into their
/// elements, so the page shows them. Returns whether any changed.
pub(crate) fn flush(ctx: &DomCtx) -> bool {
    type Pixels = Option<(u32, u32, Vec<u8>)>;
    let dirty: Vec<(NodeId, Pixels)> = {
        let mut state = ctx.state.borrow_mut();
        let canvases = &mut state.canvases;
        if canvases.dirty.is_empty() {
            return false;
        }
        let ids: Vec<NodeId> = canvases.dirty.drain().collect();
        ids.into_iter()
            .map(|id| {
                let pixels = canvases.map.get(&id).and_then(|c| c.pixmap.as_ref()).map(|p| (p.width(), p.height(), rgba_from_pixmap(p)));
                (id, pixels)
            })
            .collect()
    };
    let mut doc = ctx.doc.borrow_mut();
    for (id, pixels) in dirty {
        let image = pixels.map(|(w, h, rgba)| ImageData::Raster(RasterImageData::new(w, h, Arc::new(rgba))));
        doc.set_element_image(id, image);
    }
    true
}
