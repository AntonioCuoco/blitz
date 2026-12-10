// `<canvas>` with a 2D context: CanvasRenderingContext2D, Path2D,
// CanvasGradient, CanvasPattern, ImageData, TextMetrics, OffscreenCanvas,
// createImageBitmap. The pixels live in Rust (runtime/canvas.rs, tiny-skia);
// this file keeps the drawing state and the current path (in device space,
// as the spec transforms points when they are added) and asks Rust to draw.
// Not done: shadows, `filter`, WebGL/WebGPU contexts (getContext returns
// null for them, as browsers do when they cannot create one).
(function () {
    if (typeof __blitz_canvas_init !== "function" || !document.documentElement) return;
    const elementProto = Object.getPrototypeOf(document.documentElement);
    const tagOf = (el) => {
        try {
            return el.localName;
        } catch {
            return "";
        }
    };
    const isCanvas = (el) => tagOf(el) === "canvas";
    const finite = (...values) => values.every(Number.isFinite);
    const floats = (array) => new Float64Array(array).buffer;

    // ------------------------------------------------------------------ colors
    const named = {
        aliceblue: "f0f8ff", antiquewhite: "faebd7", aqua: "00ffff", aquamarine: "7fffd4", azure: "f0ffff", beige: "f5f5dc",
        bisque: "ffe4c4", black: "000000", blanchedalmond: "ffebcd", blue: "0000ff", blueviolet: "8a2be2", brown: "a52a2a",
        burlywood: "deb887", cadetblue: "5f9ea0", chartreuse: "7fff00", chocolate: "d2691e", coral: "ff7f50", cornflowerblue: "6495ed",
        cornsilk: "fff8dc", crimson: "dc143c", cyan: "00ffff", darkblue: "00008b", darkcyan: "008b8b", darkgoldenrod: "b8860b",
        darkgray: "a9a9a9", darkgreen: "006400", darkgrey: "a9a9a9", darkkhaki: "bdb76b", darkmagenta: "8b008b", darkolivegreen: "556b2f",
        darkorange: "ff8c00", darkorchid: "9932cc", darkred: "8b0000", darksalmon: "e9967a", darkseagreen: "8fbc8f", darkslateblue: "483d8b",
        darkslategray: "2f4f4f", darkslategrey: "2f4f4f", darkturquoise: "00ced1", darkviolet: "9400d3", deeppink: "ff1493", deepskyblue: "00bfff",
        dimgray: "696969", dimgrey: "696969", dodgerblue: "1e90ff", firebrick: "b22222", floralwhite: "fffaf0", forestgreen: "228b22",
        fuchsia: "ff00ff", gainsboro: "dcdcdc", ghostwhite: "f8f8ff", gold: "ffd700", goldenrod: "daa520", gray: "808080",
        green: "008000", greenyellow: "adff2f", grey: "808080", honeydew: "f0fff0", hotpink: "ff69b4", indianred: "cd5c5c",
        indigo: "4b0082", ivory: "fffff0", khaki: "f0e68c", lavender: "e6e6fa", lavenderblush: "fff0f5", lawngreen: "7cfc00",
        lemonchiffon: "fffacd", lightblue: "add8e6", lightcoral: "f08080", lightcyan: "e0ffff", lightgoldenrodyellow: "fafad2", lightgray: "d3d3d3",
        lightgreen: "90ee90", lightgrey: "d3d3d3", lightpink: "ffb6c1", lightsalmon: "ffa07a", lightseagreen: "20b2aa", lightskyblue: "87cefa",
        lightslategray: "778899", lightslategrey: "778899", lightsteelblue: "b0c4de", lightyellow: "ffffe0", lime: "00ff00", limegreen: "32cd32",
        linen: "faf0e6", magenta: "ff00ff", maroon: "800000", mediumaquamarine: "66cdaa", mediumblue: "0000cd", mediumorchid: "ba55d3",
        mediumpurple: "9370db", mediumseagreen: "3cb371", mediumslateblue: "7b68ee", mediumspringgreen: "00fa9a", mediumturquoise: "48d1cc", mediumvioletred: "c71585",
        midnightblue: "191970", mintcream: "f5fffa", mistyrose: "ffe4e1", moccasin: "ffe4b5", navajowhite: "ffdead", navy: "000080",
        oldlace: "fdf5e6", olive: "808000", olivedrab: "6b8e23", orange: "ffa500", orangered: "ff4500", orchid: "da70d6",
        palegoldenrod: "eee8aa", palegreen: "98fb98", paleturquoise: "afeeee", palevioletred: "db7093", papayawhip: "ffefd5", peachpuff: "ffdab9",
        peru: "cd853f", pink: "ffc0cb", plum: "dda0dd", powderblue: "b0e0e6", purple: "800080", rebeccapurple: "663399",
        red: "ff0000", rosybrown: "bc8f8f", royalblue: "4169e1", saddlebrown: "8b4513", salmon: "fa8072", sandybrown: "f4a460",
        seagreen: "2e8b57", seashell: "fff5ee", sienna: "a0522d", silver: "c0c0c0", skyblue: "87ceeb", slateblue: "6a5acd",
        slategray: "708090", slategrey: "708090", snow: "fffafa", springgreen: "00ff7f", steelblue: "4682b4", tan: "d2b48c",
        teal: "008080", thistle: "d8bfd8", tomato: "ff6347", turquoise: "40e0d0", violet: "ee82ee", wheat: "f5deb3",
        white: "ffffff", whitesmoke: "f5f5f5", yellow: "ffff00", yellowgreen: "9acd32",
    };
    const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
    const hslToRgb = (h, s, l) => {
        h = (((h % 360) + 360) % 360) / 360;
        const f = (n) => {
            const k = (n + h * 12) % 12;
            return l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1));
        };
        return [f(0) * 255, f(8) * 255, f(4) * 255];
    };
    // `[r, g, b, a]` (0-255, alpha 0-1) or null.
    const parseColor = (input) => {
        const text = String(input).trim().toLowerCase();
        if (text === "transparent") return [0, 0, 0, 0];
        if (text === "currentcolor") return [0, 0, 0, 1];
        let hex = named[text];
        if (!hex && text[0] === "#") hex = text.slice(1);
        if (hex !== undefined) {
            if (!/^[0-9a-f]+$/.test(hex) || ![3, 4, 6, 8].includes(hex.length)) return null;
            if (hex.length <= 4) hex = [...hex].map((c) => c + c).join("");
            const n = (i) => parseInt(hex.slice(i, i + 2), 16);
            return [n(0), n(2), n(4), hex.length === 8 ? n(6) / 255 : 1];
        }
        const m = /^(rgba?|hsla?|hwb)\((.*)\)$/.exec(text);
        if (!m) return null;
        const parts = m[2].split(/\s*[,/]\s*|\s+/).filter(Boolean);
        if (parts.length < 3 || parts.length > 4) return null;
        const num = (p, scale) => (p.endsWith("%") ? (parseFloat(p) / 100) * scale : parseFloat(p));
        const alpha = parts[3] === undefined ? 1 : clamp(num(parts[3], 1), 0, 1);
        let rgb;
        if (m[1].startsWith("rgb")) rgb = parts.slice(0, 3).map((p) => num(p, 255));
        else {
            const hue = parseFloat(parts[0]) * (parts[0].endsWith("turn") ? 360 : parts[0].endsWith("rad") ? 180 / Math.PI : 1);
            const a = num(parts[1], 1) / (parts[1].endsWith("%") ? 1 : 100);
            const b = num(parts[2], 1) / (parts[2].endsWith("%") ? 1 : 100);
            if (m[1] === "hwb") {
                const [w, bl] = a + b >= 1 ? [a / (a + b), b / (a + b)] : [a, b];
                rgb = hslToRgb(hue, 1, 0.5).map((c) => c * (1 - w - bl) + 255 * w);
            } else {
                rgb = hslToRgb(hue, clamp(a, 0, 1), clamp(b, 0, 1));
            }
        }
        if (!rgb.every(Number.isFinite) || !Number.isFinite(alpha)) return null;
        return [...rgb.map((c) => Math.round(clamp(c, 0, 255))), alpha];
    };
    const serializeColor = ([r, g, b, a]) => {
        if (a === 1) return "#" + [r, g, b].map((c) => c.toString(16).padStart(2, "0")).join("");
        return `rgba(${r}, ${g}, ${b}, ${Math.round(a * 1000) / 1000})`;
    };

    // -------------------------------------------------------------------- fonts
    // The CSS `font` shorthand: [style] [variant] [weight] [stretch] size[/line-height] family.
    const parseFont = (text) => {
        const m = /^\s*((?:(?:normal|italic|oblique|small-caps|bold|bolder|lighter|[1-9]00|(?:ultra-|extra-|semi-)?(?:condensed|expanded))\s+)*)([\d.]+)(px|pt|pc|in|cm|mm|em|rem|%|q)(?:\s*\/\s*[^\s]+)?\s+(.+)$/i.exec(String(text));
        if (!m) return null;
        const words = m[1].trim().toLowerCase().split(/\s+/).filter(Boolean);
        const factor = { px: 1, pt: 4 / 3, pc: 16, in: 96, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, em: 10, rem: 16, "%": 0.1 }[m[3].toLowerCase()];
        const size = parseFloat(m[2]) * factor;
        if (!Number.isFinite(size)) return null;
        let weight = 400;
        for (const w of words) {
            if (w === "bold" || w === "bolder") weight = 700;
            else if (w === "lighter") weight = 300;
            else if (/^[1-9]00$/.test(w)) weight = Number(w);
        }
        return { family: m[4].trim(), size, weight, italic: words.includes("italic") || words.includes("oblique"), smallCaps: words.includes("small-caps") };
    };
    const serializeFont = (f) =>
        [f.italic ? "italic" : "", f.smallCaps ? "small-caps" : "", f.weight === 700 ? "bold" : f.weight !== 400 ? String(f.weight) : "", `${f.size}px`, f.family].filter(Boolean).join(" ");

    // ------------------------------------------------------------------- matrix
    // [a, b, c, d, e, f]: x' = a x + c y + e, y' = b x + d y + f
    const IDENTITY = [1, 0, 0, 1, 0, 0];
    const multiply = (m, n) => [
        m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5],
    ];
    const invert = (m) => {
        const det = m[0] * m[3] - m[1] * m[2];
        if (!det || !Number.isFinite(det)) return null;
        return [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det, (m[2] * m[5] - m[3] * m[4]) / det, (m[1] * m[4] - m[0] * m[5]) / det];
    };
    const apply = (m, x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    const matrixFrom = (init) => {
        if (init === undefined) return IDENTITY.slice();
        const m = DOMMatrix.fromMatrix(init);
        return [m.a, m.b, m.c, m.d, m.e, m.f];
    };

    // -------------------------------------------------------------------- paths
    // Path commands: 0 x y | 1 x y | 2 cx cy x y | 3 c1x c1y c2x c2y x y | 4.
    // A path keeps its commands and where the last subpath starts.
    const newPath = () => ({ ops: [], start: null, last: null });
    const ensureStart = (path, x, y) => {
        if (path.last === null) {
            path.ops.push(0, x, y);
            path.start = path.last = [x, y];
        }
    };
    const pushMove = (path, x, y) => {
        path.ops.push(0, x, y);
        path.start = path.last = [x, y];
    };
    const pushLine = (path, x, y) => {
        if (path.last === null) return pushMove(path, x, y);
        path.ops.push(1, x, y);
        path.last = [x, y];
    };
    const pushCubic = (path, c1x, c1y, c2x, c2y, x, y) => {
        path.ops.push(3, c1x, c1y, c2x, c2y, x, y);
        path.last = [x, y];
    };
    const pushClose = (path) => {
        if (path.last === null) return;
        path.ops.push(4);
        path.last = path.start;
        path.ops.push(0, path.start[0], path.start[1]);
    };
    // An elliptical arc in user space, as cubic Béziers mapped by `m`.
    const pushArc = (path, m, cx, cy, rx, ry, rotation, start, end, ccw) => {
        let sweep = end - start;
        const full = Math.PI * 2;
        if (!ccw && sweep >= full) sweep = full;
        else if (ccw && -sweep >= full) sweep = -full;
        else {
            sweep = ((sweep % full) + full) % full;
            if (ccw) sweep = sweep === 0 ? 0 : sweep - full;
            if (!ccw && sweep === 0 && end !== start) sweep = 0;
        }
        const cosR = Math.cos(rotation), sinR = Math.sin(rotation);
        const point = (t) => {
            const x = rx * Math.cos(t), y = ry * Math.sin(t);
            return apply(m, cx + x * cosR - y * sinR, cy + x * sinR + y * cosR);
        };
        const derivative = (t) => {
            const x = -rx * Math.sin(t), y = ry * Math.cos(t);
            return [x * cosR - y * sinR, x * sinR + y * cosR];
        };
        const [sx, sy] = point(start);
        if (path.last === null) pushMove(path, sx, sy);
        else pushLine(path, sx, sy);
        const segments = Math.max(1, Math.ceil(Math.abs(sweep) / (Math.PI / 2)));
        const step = sweep / segments;
        const k = (4 / 3) * Math.tan(step / 4);
        let t = start;
        for (let i = 0; i < segments; i++) {
            const t2 = t + step;
            const [d1x, d1y] = derivative(t), [d2x, d2y] = derivative(t2);
            const p1 = [cx + rx * Math.cos(t) * cosR - ry * Math.sin(t) * sinR, cy + rx * Math.cos(t) * sinR + ry * Math.sin(t) * cosR];
            const p2 = [cx + rx * Math.cos(t2) * cosR - ry * Math.sin(t2) * sinR, cy + rx * Math.cos(t2) * sinR + ry * Math.sin(t2) * cosR];
            const c1 = apply(m, p1[0] + k * d1x, p1[1] + k * d1y);
            const c2 = apply(m, p2[0] - k * d2x, p2[1] - k * d2y);
            const end2 = apply(m, p2[0], p2[1]);
            pushCubic(path, c1[0], c1[1], c2[0], c2[1], end2[0], end2[1]);
            t = t2;
        }
    };
    // The path methods shared by the context and Path2D; `m()` is the
    // transform for new points (the context's, or the identity for Path2D).
    const pathMethods = (pathOf, m) => ({
        moveTo(x, y) {
            if (!finite(x, y)) return;
            const [px, py] = apply(m(this), x, y);
            pushMove(pathOf(this), px, py);
        },
        lineTo(x, y) {
            if (!finite(x, y)) return;
            const [px, py] = apply(m(this), x, y);
            pushLine(pathOf(this), px, py);
        },
        quadraticCurveTo(cx, cy, x, y) {
            if (!finite(cx, cy, x, y)) return;
            const path = pathOf(this), t = m(this);
            const [qx, qy] = apply(t, cx, cy), [ex, ey] = apply(t, x, y);
            ensureStart(path, qx, qy);
            path.ops.push(2, qx, qy, ex, ey);
            path.last = [ex, ey];
        },
        bezierCurveTo(c1x, c1y, c2x, c2y, x, y) {
            if (!finite(c1x, c1y, c2x, c2y, x, y)) return;
            const path = pathOf(this), t = m(this);
            const a = apply(t, c1x, c1y), b = apply(t, c2x, c2y), e = apply(t, x, y);
            ensureStart(path, a[0], a[1]);
            pushCubic(path, a[0], a[1], b[0], b[1], e[0], e[1]);
        },
        arc(x, y, r, start, end, ccw = false) {
            if (!finite(x, y, r, start, end)) return;
            if (r < 0) throw new DOMException(`Failed to execute 'arc': The radius provided (${r}) is negative.`, "IndexSizeError");
            pushArc(pathOf(this), m(this), x, y, r, r, 0, start, end, Boolean(ccw));
        },
        ellipse(x, y, rx, ry, rotation, start, end, ccw = false) {
            if (!finite(x, y, rx, ry, rotation, start, end)) return;
            if (rx < 0 || ry < 0) throw new DOMException("Failed to execute 'ellipse': The radius provided is negative.", "IndexSizeError");
            pushArc(pathOf(this), m(this), x, y, rx, ry, rotation, start, end, Boolean(ccw));
        },
        arcTo(x1, y1, x2, y2, r) {
            if (!finite(x1, y1, x2, y2, r)) return;
            if (r < 0) throw new DOMException(`Failed to execute 'arcTo': The radius provided (${r}) is negative.`, "IndexSizeError");
            const path = pathOf(this), t = m(this);
            const inv = invert(t);
            if (path.last === null) {
                const [px, py] = apply(t, x1, y1);
                pushMove(path, px, py);
            }
            const [x0, y0] = inv ? apply(inv, path.last[0], path.last[1]) : [x1, y1];
            const v1 = [x0 - x1, y0 - y1], v2 = [x2 - x1, y2 - y1];
            const l1 = Math.hypot(...v1), l2 = Math.hypot(...v2);
            const cross = v1[0] * v2[1] - v1[1] * v2[0];
            if (l1 === 0 || l2 === 0 || r === 0 || Math.abs(cross) < 1e-9) {
                const [px, py] = apply(t, x1, y1);
                return pushLine(path, px, py);
            }
            const angle = Math.acos(clamp((v1[0] * v2[0] + v1[1] * v2[1]) / (l1 * l2), -1, 1));
            const dist = r / Math.tan(angle / 2);
            const t1 = [x1 + (v1[0] / l1) * dist, y1 + (v1[1] / l1) * dist];
            const t2 = [x1 + (v2[0] / l2) * dist, y1 + (v2[1] / l2) * dist];
            const bisector = [v1[0] / l1 + v2[0] / l2, v1[1] / l1 + v2[1] / l2];
            const bl = Math.hypot(...bisector);
            const centerDist = Math.hypot(dist, r);
            const c = [x1 + (bisector[0] / bl) * centerDist, y1 + (bisector[1] / bl) * centerDist];
            const a1 = Math.atan2(t1[1] - c[1], t1[0] - c[0]);
            const a2 = Math.atan2(t2[1] - c[1], t2[0] - c[0]);
            pushArc(path, t, c[0], c[1], r, r, 0, a1, a2, cross > 0);
        },
        rect(x, y, w, h) {
            if (!finite(x, y, w, h)) return;
            const path = pathOf(this), t = m(this);
            const p = [apply(t, x, y), apply(t, x + w, y), apply(t, x + w, y + h), apply(t, x, y + h)];
            pushMove(path, ...p[0]);
            for (const q of p.slice(1)) pushLine(path, ...q);
            pushClose(path);
        },
        roundRect(x, y, w, h, radii = 0) {
            if (!finite(x, y, w, h)) return;
            const list = Array.isArray(radii) || (radii && typeof radii[Symbol.iterator] === "function") ? [...radii] : [radii];
            if (list.length < 1 || list.length > 4) throw new RangeError(`Failed to execute 'roundRect': ${list.length} radii provided. Between one and four radii are necessary.`);
            const rs = list.map((r) => (typeof r === "object" && r !== null ? [Number(r.x ?? 0), Number(r.y ?? 0)] : [Number(r), Number(r)]));
            if (rs.some(([a, b]) => a < 0 || b < 0)) throw new RangeError("Failed to execute 'roundRect': Radius value is negative.");
            const [tl, tr, br, bl] = rs.length === 1 ? [rs[0], rs[0], rs[0], rs[0]] : rs.length === 2 ? [rs[0], rs[1], rs[0], rs[1]] : rs.length === 3 ? [rs[0], rs[1], rs[2], rs[1]] : rs;
            const W = Math.abs(w), H = Math.abs(h);
            const scale = Math.min(1, W / (tl[0] + tr[0] || 1), W / (bl[0] + br[0] || 1), H / (tl[1] + bl[1] || 1), H / (tr[1] + br[1] || 1));
            const s = (r) => [r[0] * scale, r[1] * scale];
            const [a, b, c, d] = [s(tl), s(tr), s(br), s(bl)];
            const path = pathOf(this), t = m(this);
            const x0 = Math.min(x, x + w), y0 = Math.min(y, y + h);
            pushMove(path, ...apply(t, x0 + a[0], y0));
            pushLine(path, ...apply(t, x0 + W - b[0], y0));
            if (b[0] || b[1]) pushArc(path, t, x0 + W - b[0], y0 + b[1], b[0], b[1], 0, -Math.PI / 2, 0, false);
            pushLine(path, ...apply(t, x0 + W, y0 + H - c[1]));
            if (c[0] || c[1]) pushArc(path, t, x0 + W - c[0], y0 + H - c[1], c[0], c[1], 0, 0, Math.PI / 2, false);
            pushLine(path, ...apply(t, x0 + d[0], y0 + H));
            if (d[0] || d[1]) pushArc(path, t, x0 + d[0], y0 + H - d[1], d[0], d[1], 0, Math.PI / 2, Math.PI, false);
            pushLine(path, ...apply(t, x0, y0 + a[1]));
            if (a[0] || a[1]) pushArc(path, t, x0 + a[0], y0 + a[1], a[0], a[1], 0, Math.PI, Math.PI * 1.5, false);
            pushClose(path);
        },
        closePath() {
            pushClose(pathOf(this));
        },
    });
    // Commands mapped by a matrix (affine maps keep Béziers Béziers).
    const transformOps = (ops, t) => {
        const out = [];
        for (let i = 0; i < ops.length; ) {
            const kind = ops[i];
            const count = kind === 0 || kind === 1 ? 2 : kind === 2 ? 4 : kind === 3 ? 6 : 0;
            out.push(kind);
            for (let j = 0; j < count; j += 2) out.push(...apply(t, ops[i + 1 + j], ops[i + 2 + j]));
            i += 1 + count;
        }
        return out;
    };
    // Points along the path (curves flattened), as polygons.
    const flatten = (ops) => {
        const polys = [];
        let poly = null, last = [0, 0];
        for (let i = 0; i < ops.length; ) {
            const kind = ops[i];
            if (kind === 0) {
                poly = [[ops[i + 1], ops[i + 2]]];
                polys.push(poly);
                last = poly[0];
                i += 3;
            } else if (kind === 1) {
                last = [ops[i + 1], ops[i + 2]];
                poly?.push(last);
                i += 3;
            } else if (kind === 2 || kind === 3) {
                const pts = kind === 2 ? [last, [ops[i + 1], ops[i + 2]], [ops[i + 3], ops[i + 4]]] : [last, [ops[i + 1], ops[i + 2]], [ops[i + 3], ops[i + 4]], [ops[i + 5], ops[i + 6]]];
                for (let s = 1; s <= 16; s++) {
                    const u = s / 16;
                    const p = kind === 2
                        ? [0, 1].map((k) => (1 - u) ** 2 * pts[0][k] + 2 * (1 - u) * u * pts[1][k] + u ** 2 * pts[2][k])
                        : [0, 1].map((k) => (1 - u) ** 3 * pts[0][k] + 3 * (1 - u) ** 2 * u * pts[1][k] + 3 * (1 - u) * u ** 2 * pts[2][k] + u ** 3 * pts[3][k]);
                    poly?.push(p);
                }
                last = pts[pts.length - 1];
                i += kind === 2 ? 5 : 7;
            } else {
                if (poly) poly.closed = true;
                i += 1;
            }
        }
        return polys;
    };
    const insidePath = (ops, x, y, evenOdd) => {
        let winding = 0, crossings = 0;
        for (const poly of flatten(ops)) {
            for (let i = 0; i < poly.length; i++) {
                const [x1, y1] = poly[i], [x2, y2] = poly[(i + 1) % poly.length];
                if ((y1 <= y) !== (y2 <= y)) {
                    const xi = x1 + ((y - y1) / (y2 - y1)) * (x2 - x1);
                    if (xi > x) {
                        crossings++;
                        winding += y2 > y1 ? 1 : -1;
                    }
                }
            }
        }
        return evenOdd ? crossings % 2 === 1 : winding !== 0;
    };
    const nearStroke = (ops, x, y, halfWidth) => {
        for (const poly of flatten(ops)) {
            const n = poly.closed ? poly.length : poly.length - 1;
            for (let i = 0; i < n; i++) {
                const [x1, y1] = poly[i], [x2, y2] = poly[(i + 1) % poly.length];
                const dx = x2 - x1, dy = y2 - y1;
                const len = dx * dx + dy * dy;
                const u = len ? clamp(((x - x1) * dx + (y - y1) * dy) / len, 0, 1) : 0;
                if (Math.hypot(x - (x1 + u * dx), y - (y1 + u * dy)) <= halfWidth) return true;
            }
        }
        return false;
    };

    // SVG path data, for `new Path2D("M 0 0 L 10 10 Z")`.
    const parseSvgPath = (d, path) => {
        const tokens = String(d).match(/[a-zA-Z]|[-+]?(?:\d*\.\d+|\d+\.?)(?:[eE][-+]?\d+)?/g) ?? [];
        let i = 0, cmd = "", cx = 0, cy = 0, sx = 0, sy = 0, lastC = null, lastQ = null;
        const num = () => Number(tokens[i++]);
        const methods = path;
        let guard = 0;
        while (i < tokens.length && guard++ < 1e6) {
            if (/[a-zA-Z]/.test(tokens[i])) cmd = tokens[i++];
            else if (!cmd) break;
            const rel = cmd === cmd.toLowerCase() && cmd.toLowerCase() !== "z";
            const ox = rel ? cx : 0, oy = rel ? cy : 0;
            switch (cmd.toLowerCase()) {
                case "m": {
                    cx = ox + num(); cy = oy + num(); sx = cx; sy = cy;
                    methods.moveTo(cx, cy);
                    cmd = rel ? "l" : "L";
                    lastC = lastQ = null;
                    break;
                }
                case "l": cx = ox + num(); cy = oy + num(); methods.lineTo(cx, cy); lastC = lastQ = null; break;
                case "h": cx = ox + num(); methods.lineTo(cx, cy); lastC = lastQ = null; break;
                case "v": cy = oy + num(); methods.lineTo(cx, cy); lastC = lastQ = null; break;
                case "c": {
                    const x1 = ox + num(), y1 = oy + num(), x2 = ox + num(), y2 = oy + num();
                    cx = ox + num(); cy = oy + num();
                    methods.bezierCurveTo(x1, y1, x2, y2, cx, cy);
                    lastC = [x2, y2]; lastQ = null;
                    break;
                }
                case "s": {
                    const x1 = lastC ? 2 * cx - lastC[0] : cx, y1 = lastC ? 2 * cy - lastC[1] : cy;
                    const x2 = ox + num(), y2 = oy + num();
                    cx = ox + num(); cy = oy + num();
                    methods.bezierCurveTo(x1, y1, x2, y2, cx, cy);
                    lastC = [x2, y2]; lastQ = null;
                    break;
                }
                case "q": {
                    const x1 = ox + num(), y1 = oy + num();
                    cx = ox + num(); cy = oy + num();
                    methods.quadraticCurveTo(x1, y1, cx, cy);
                    lastQ = [x1, y1]; lastC = null;
                    break;
                }
                case "t": {
                    const x1 = lastQ ? 2 * cx - lastQ[0] : cx, y1 = lastQ ? 2 * cy - lastQ[1] : cy;
                    cx = ox + num(); cy = oy + num();
                    methods.quadraticCurveTo(x1, y1, cx, cy);
                    lastQ = [x1, y1]; lastC = null;
                    break;
                }
                case "a": {
                    let rx = Math.abs(num()), ry = Math.abs(num());
                    const phi = (num() * Math.PI) / 180, large = num() !== 0, sweep = num() !== 0;
                    const x = ox + num(), y = oy + num();
                    if (rx === 0 || ry === 0) {
                        methods.lineTo(x, y);
                    } else {
                        // Endpoint to center parameterization (SVG implementation notes).
                        const cos = Math.cos(phi), sin = Math.sin(phi);
                        const dx = (cx - x) / 2, dy = (cy - y) / 2;
                        const x1p = cos * dx + sin * dy, y1p = -sin * dx + cos * dy;
                        const lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
                        if (lambda > 1) { rx *= Math.sqrt(lambda); ry *= Math.sqrt(lambda); }
                        const sign = large === sweep ? -1 : 1;
                        const num2 = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
                        const coef = sign * Math.sqrt(Math.max(0, num2 / (rx * rx * y1p * y1p + ry * ry * x1p * x1p)));
                        const cxp = (coef * rx * y1p) / ry, cyp = (-coef * ry * x1p) / rx;
                        const ccx = cos * cxp - sin * cyp + (cx + x) / 2, ccy = sin * cxp + cos * cyp + (cy + y) / 2;
                        const angle = (ux, uy, vx, vy) => Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
                        const t1 = angle(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry);
                        let dt = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
                        if (!sweep && dt > 0) dt -= Math.PI * 2;
                        if (sweep && dt < 0) dt += Math.PI * 2;
                        methods.ellipse(ccx, ccy, rx, ry, phi, t1, t1 + dt, !sweep);
                    }
                    cx = x; cy = y; lastC = lastQ = null;
                    break;
                }
                case "z": methods.closePath(); cx = sx; cy = sy; lastC = lastQ = null; cmd = ""; break;
                default: return;
            }
        }
    };

    // ------------------------------------------------------------------ Path2D
    const pathData = new WeakMap();
    class Path2D {
        constructor(init = undefined) {
            const path = newPath();
            pathData.set(this, path);
            if (init instanceof Path2D) {
                const other = pathData.get(init);
                path.ops = other.ops.slice();
                path.start = other.start;
                path.last = other.last;
            } else if (init !== undefined) {
                parseSvgPath(init, this);
            }
        }
        addPath(path, transform = undefined) {
            if (!(path instanceof Path2D)) throw new TypeError("Failed to execute 'addPath' on 'Path2D': parameter 1 is not of type 'Path2D'.");
            const other = pathData.get(path);
            const mine = pathData.get(this);
            mine.ops.push(...transformOps(other.ops, matrixFrom(transform)));
            if (other.last) {
                const t = matrixFrom(transform);
                mine.last = apply(t, ...other.last);
                mine.start = apply(t, ...other.start);
            }
        }
    }
    Object.assign(Path2D.prototype, pathMethods((p) => pathData.get(p), () => IDENTITY));

    // ------------------------------------------------------------ gradients etc.
    const gradientData = new WeakMap();
    class CanvasGradient {
        constructor(key) {
            if (key !== gradientData) throw new TypeError("Illegal constructor");
        }
        addColorStop(offset, color) {
            const o = Number(offset);
            if (!(o >= 0 && o <= 1)) throw new DOMException(`Failed to execute 'addColorStop': The provided value (${offset}) is outside the range (0.0, 1.0).`, "IndexSizeError");
            const c = parseColor(color);
            if (!c) throw new DOMException(`Failed to execute 'addColorStop': The value provided ('${color}') could not be parsed as a color.`, "SyntaxError");
            const data = gradientData.get(this);
            data.stops.push([o, ...c]);
            data.stops.sort((a, b) => a[0] - b[0]);
        }
    }
    const patternData = new WeakMap();
    class CanvasPattern {
        constructor(key) {
            if (key !== patternData) throw new TypeError("Illegal constructor");
        }
        setTransform(transform = undefined) {
            patternData.get(this).transform = matrixFrom(transform);
        }
    }

    class ImageData {
        constructor(a, b, c = undefined, d = undefined) {
            let width, height, data;
            if (a instanceof Uint8ClampedArray) {
                data = a;
                width = Number(b) >>> 0;
                if (!width || data.length % 4 || (data.length / 4) % width) throw new DOMException("Failed to construct 'ImageData': The input data length is not a multiple of (4 * width).", "IndexSizeError");
                height = c === undefined ? data.length / 4 / width : Number(c) >>> 0;
                if (height * width * 4 !== data.length) throw new DOMException("Failed to construct 'ImageData': The input data length is not equal to (4 * width * height).", "IndexSizeError");
            } else {
                width = Number(a) >>> 0;
                height = Number(b) >>> 0;
                if (!width || !height) throw new DOMException("Failed to construct 'ImageData': The source width is zero or not a number.", "IndexSizeError");
                data = new Uint8ClampedArray(width * height * 4);
            }
            Object.defineProperties(this, {
                width: { value: width, enumerable: true },
                height: { value: height, enumerable: true },
                data: { value: data, enumerable: true },
                colorSpace: { value: "srgb", enumerable: true },
            });
        }
    }

    class TextMetrics {
        constructor(key, values) {
            if (key !== patternData) throw new TypeError("Illegal constructor");
            Object.assign(this, values);
        }
    }

    // ----------------------------------------------------------------- context
    const contexts = new WeakMap(); // canvas element -> context
    const internals = new WeakMap(); // context -> state
    const defaults = () => ({
        fillStyle: [0, 0, 0, 1],
        strokeStyle: [0, 0, 0, 1],
        globalAlpha: 1,
        globalCompositeOperation: "source-over",
        lineWidth: 1,
        lineCap: "butt",
        lineJoin: "miter",
        miterLimit: 10,
        lineDash: [],
        lineDashOffset: 0,
        font: { family: "sans-serif", size: 10, weight: 400, italic: false, smallCaps: false },
        textAlign: "start",
        textBaseline: "alphabetic",
        direction: "inherit",
        letterSpacing: "0px",
        wordSpacing: "0px",
        fontKerning: "auto",
        fontStretch: "normal",
        fontVariantCaps: "normal",
        textRendering: "auto",
        imageSmoothingEnabled: true,
        imageSmoothingQuality: "low",
        shadowBlur: 0,
        shadowColor: [0, 0, 0, 0],
        shadowOffsetX: 0,
        shadowOffsetY: 0,
        filter: "none",
        transform: IDENTITY.slice(),
    });
    const stateOf = (ctx) => {
        const s = internals.get(ctx);
        if (!s) throw new TypeError("Illegal invocation");
        return s;
    };
    const compositeOps = new Set([
        "source-over", "source-in", "source-out", "source-atop", "destination-over", "destination-in", "destination-out",
        "destination-atop", "lighter", "copy", "xor", "multiply", "screen", "overlay", "darken", "lighten", "color-dodge",
        "color-burn", "hard-light", "soft-light", "difference", "exclusion", "hue", "saturation", "color", "luminosity",
    ]);
    // The paint descriptor for a style; `inUserSpace` for strokes (Rust
    // applies the transform), otherwise gradients get the current transform.
    const paintOf = (s, style, inUserSpace) => {
        const t = inUserSpace ? IDENTITY : s.current.transform;
        if (Array.isArray(style)) return { paint: [0, ...style], image: null };
        const gradient = gradientData.get(style);
        if (gradient) {
            const stops = [gradient.stops.length, ...gradient.stops.flat()];
            if (gradient.kind === 1) return { paint: [1, ...gradient.coords, ...t, ...stops], image: null };
            if (gradient.kind === 2) return { paint: [2, ...gradient.coords, ...t, ...stops], image: null };
            return { paint: [3, ...gradient.coords, ...t, ...stops], image: null };
        }
        const pattern = patternData.get(style);
        if (pattern) {
            const pt = multiply(t, pattern.transform);
            return { paint: [4, pattern.repeatX ? 1 : 0, pattern.repeatY ? 1 : 0, ...pt, s.current.imageSmoothingEnabled ? 1 : 0], image: pattern.image };
        }
        return { paint: [0, 0, 0, 0, 1], image: null };
    };
    const strokeParams = (s) => {
        const c = s.current;
        return [c.lineWidth, { butt: 0, round: 1, square: 2 }[c.lineCap], { miter: 0, round: 1, bevel: 2 }[c.lineJoin], c.miterLimit, c.lineDashOffset, ...c.lineDash];
    };
    const sourceImage = (image) => {
        if (image instanceof OffscreenCanvas || image instanceof ImageBitmap) return backing.get(image);
        return image;
    };
    // Width and height of something drawImage/createPattern accepts.
    const sourceSize = (image) => {
        if (image instanceof ImageData) return [image.width, image.height];
        const element = sourceImage(image);
        if (!element || (typeof element !== "object")) return null;
        const tag = tagOf(element);
        if (tag !== "img" && tag !== "canvas" && tag !== "image") return null;
        if (tag === "canvas" && !contexts.has(element)) return [element.width, element.height];
        return __blitz_canvas_source_size(element);
    };
    const checkSource = (image, method) => {
        const ok = image instanceof ImageData || image instanceof OffscreenCanvas || image instanceof ImageBitmap ||
            (image && typeof image === "object" && ["img", "canvas", "image", "video"].includes(tagOf(image)));
        if (!ok) throw new TypeError(`Failed to execute '${method}' on 'CanvasRenderingContext2D': The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'.`);
    };

    class CanvasRenderingContext2D {
        constructor(key) {
            if (key !== internals) throw new TypeError("Illegal constructor");
        }
        get canvas() { return stateOf(this).canvas; }
        getContextAttributes() {
            const s = stateOf(this);
            return { alpha: s.attributes.alpha, colorSpace: "srgb", desynchronized: false, willReadFrequently: s.attributes.willReadFrequently };
        }
        isContextLost() { return false; }

        // -- state
        save() {
            const s = stateOf(this);
            s.stack.push({ ...s.current, lineDash: s.current.lineDash.slice(), transform: s.current.transform.slice() });
            __blitz_canvas_save(s.node);
        }
        restore() {
            const s = stateOf(this);
            if (!s.stack.length) return;
            s.current = s.stack.pop();
            __blitz_canvas_restore(s.node, false);
        }
        reset() {
            const s = stateOf(this);
            s.current = defaults();
            s.stack = [];
            s.path = newPath();
            __blitz_canvas_init(s.node, s.width, s.height);
        }

        // -- transforms
        scale(x, y) { if (finite(x, y)) this.transform(x, 0, 0, y, 0, 0); }
        rotate(angle) {
            if (!finite(angle)) return;
            const c = Math.cos(angle), s = Math.sin(angle);
            this.transform(c, s, -s, c, 0, 0);
        }
        translate(x, y) { if (finite(x, y)) this.transform(1, 0, 0, 1, x, y); }
        transform(a, b, c, d, e, f) {
            if (!finite(a, b, c, d, e, f)) return;
            const s = stateOf(this);
            s.current.transform = multiply(s.current.transform, [a, b, c, d, e, f]);
        }
        setTransform(a = undefined, b, c, d, e, f) {
            const s = stateOf(this);
            if (typeof a === "object" || a === undefined) s.current.transform = matrixFrom(a);
            else if (finite(a, b, c, d, e, f)) s.current.transform = [a, b, c, d, e, f];
        }
        resetTransform() { stateOf(this).current.transform = IDENTITY.slice(); }
        getTransform() {
            const [a, b, c, d, e, f] = stateOf(this).current.transform;
            return new DOMMatrix([a, b, c, d, e, f]);
        }

        // -- styles
        get fillStyle() { return styleOut(stateOf(this).current.fillStyle); }
        set fillStyle(v) { setStyle(stateOf(this), "fillStyle", v); }
        get strokeStyle() { return styleOut(stateOf(this).current.strokeStyle); }
        set strokeStyle(v) { setStyle(stateOf(this), "strokeStyle", v); }
        get shadowColor() { return serializeColor(stateOf(this).current.shadowColor); }
        set shadowColor(v) { const c = parseColor(v); if (c) stateOf(this).current.shadowColor = c; }
        get globalAlpha() { return stateOf(this).current.globalAlpha; }
        set globalAlpha(v) { v = Number(v); if (v >= 0 && v <= 1) stateOf(this).current.globalAlpha = v; }
        get globalCompositeOperation() { return stateOf(this).current.globalCompositeOperation; }
        set globalCompositeOperation(v) { v = String(v); if (compositeOps.has(v)) stateOf(this).current.globalCompositeOperation = v; }
        get lineWidth() { return stateOf(this).current.lineWidth; }
        set lineWidth(v) { v = Number(v); if (v > 0 && Number.isFinite(v)) stateOf(this).current.lineWidth = v; }
        get lineCap() { return stateOf(this).current.lineCap; }
        set lineCap(v) { if (["butt", "round", "square"].includes(v)) stateOf(this).current.lineCap = v; }
        get lineJoin() { return stateOf(this).current.lineJoin; }
        set lineJoin(v) { if (["miter", "round", "bevel"].includes(v)) stateOf(this).current.lineJoin = v; }
        get miterLimit() { return stateOf(this).current.miterLimit; }
        set miterLimit(v) { v = Number(v); if (v > 0 && Number.isFinite(v)) stateOf(this).current.miterLimit = v; }
        get lineDashOffset() { return stateOf(this).current.lineDashOffset; }
        set lineDashOffset(v) { v = Number(v); if (Number.isFinite(v)) stateOf(this).current.lineDashOffset = v; }
        setLineDash(segments) {
            const list = [...segments].map(Number);
            if (list.some((n) => !Number.isFinite(n) || n < 0)) return;
            stateOf(this).current.lineDash = list.length % 2 ? [...list, ...list] : list;
        }
        getLineDash() { return stateOf(this).current.lineDash.slice(); }
        get font() { return serializeFont(stateOf(this).current.font); }
        set font(v) { const f = parseFont(v); if (f) stateOf(this).current.font = f; }

        createLinearGradient(x0, y0, x1, y1) {
            if (!finite(x0, y0, x1, y1)) throw new TypeError("Failed to execute 'createLinearGradient': The provided double value is non-finite.");
            const g = new CanvasGradient(gradientData);
            gradientData.set(g, { kind: 1, coords: [x0, y0, x1, y1], stops: [] });
            return g;
        }
        createRadialGradient(x0, y0, r0, x1, y1, r1) {
            if (!finite(x0, y0, r0, x1, y1, r1)) throw new TypeError("Failed to execute 'createRadialGradient': The provided double value is non-finite.");
            if (r0 < 0 || r1 < 0) throw new DOMException("Failed to execute 'createRadialGradient': The radius provided is negative.", "IndexSizeError");
            const g = new CanvasGradient(gradientData);
            gradientData.set(g, { kind: 2, coords: [x0, y0, r0, x1, y1, r1], stops: [] });
            return g;
        }
        createConicGradient(angle, x, y) {
            const g = new CanvasGradient(gradientData);
            gradientData.set(g, { kind: 3, coords: [Number(angle), Number(x), Number(y)], stops: [] });
            return g;
        }
        createPattern(image, repetition = "repeat") {
            checkSource(image, "createPattern");
            const rep = repetition === null || repetition === "" ? "repeat" : String(repetition);
            if (!["repeat", "repeat-x", "repeat-y", "no-repeat"].includes(rep)) throw new DOMException(`Failed to execute 'createPattern': The provided type ('${rep}') is not one of 'repeat', 'repeat-x', 'repeat-y', or 'no-repeat'.`, "SyntaxError");
            let source = sourceImage(image);
            if (image instanceof ImageData) {
                const copy = document.createElement("canvas");
                copy.width = image.width;
                copy.height = image.height;
                copy.getContext("2d").putImageData(image, 0, 0);
                source = copy;
            }
            if (!sourceSize(image)) return null;
            const p = new CanvasPattern(patternData);
            patternData.set(p, { image: source, repeatX: rep === "repeat" || rep === "repeat-x", repeatY: rep === "repeat" || rep === "repeat-y", transform: IDENTITY.slice() });
            return p;
        }

        // -- paths
        beginPath() { stateOf(this).path = newPath(); }
        fill(a = undefined, b = undefined) {
            const s = stateOf(this);
            const [ops, rule] = a instanceof Path2D ? [transformOps(pathData.get(a).ops, s.current.transform), b] : [s.path.ops, a];
            draw(s, "fill", ops, rule === "evenodd");
        }
        stroke(path = undefined) {
            const s = stateOf(this);
            if (path instanceof Path2D) drawStroke(s, pathData.get(path).ops, false);
            else drawStroke(s, s.path.ops, true);
        }
        clip(a = undefined, b = undefined) {
            const s = stateOf(this);
            const [ops, rule] = a instanceof Path2D ? [transformOps(pathData.get(a).ops, s.current.transform), b] : [s.path.ops, a];
            __blitz_canvas_clip(s.node, floats(ops), rule === "evenodd");
        }
        isPointInPath(a, b, c = undefined, d = undefined) {
            const s = stateOf(this);
            if (a instanceof Path2D) return insidePath(transformOps(pathData.get(a).ops, s.current.transform), Number(b), Number(c), d === "evenodd");
            return insidePath(s.path.ops, Number(a), Number(b), c === "evenodd");
        }
        isPointInStroke(a, b, c = undefined) {
            const s = stateOf(this);
            const [ops, x, y] = a instanceof Path2D ? [transformOps(pathData.get(a).ops, s.current.transform), Number(b), Number(c)] : [s.path.ops, Number(a), Number(b)];
            const t = s.current.transform;
            const scale = Math.sqrt(Math.abs(t[0] * t[3] - t[1] * t[2])) || 1;
            return nearStroke(ops, x, y, (s.current.lineWidth * scale) / 2);
        }

        // -- rectangles
        fillRect(x, y, w, h) {
            if (!finite(x, y, w, h)) return;
            const s = stateOf(this);
            draw(s, "fill", rectOps(s.current.transform, x, y, w, h), false);
        }
        strokeRect(x, y, w, h) {
            if (!finite(x, y, w, h)) return;
            const s = stateOf(this);
            drawStroke(s, rectOps(IDENTITY, x, y, w, h), false);
        }
        clearRect(x, y, w, h) {
            if (!finite(x, y, w, h)) return;
            const s = stateOf(this);
            __blitz_canvas_fill(s.node, floats(rectOps(s.current.transform, x, y, w, h)), false, floats([0, 0, 0, 0, 1]), 1, "clear", null);
        }

        // -- text
        fillText(text, x, y, maxWidth = undefined) { drawText(stateOf(this), text, x, y, maxWidth, true); }
        strokeText(text, x, y, maxWidth = undefined) { drawText(stateOf(this), text, x, y, maxWidth, false); }
        measureText(text) {
            const s = stateOf(this);
            const [width, ascent, descent, left, right, inkAscent, inkDescent] = __blitz_canvas_measure_text(s.node, String(text), fontArg(s));
            return new TextMetrics(patternData, {
                width,
                actualBoundingBoxLeft: left,
                actualBoundingBoxRight: right,
                actualBoundingBoxAscent: inkAscent,
                actualBoundingBoxDescent: inkDescent,
                fontBoundingBoxAscent: ascent,
                fontBoundingBoxDescent: descent,
                emHeightAscent: ascent,
                emHeightDescent: descent,
                hangingBaseline: ascent * 0.8,
                alphabeticBaseline: 0,
                ideographicBaseline: -descent,
            });
        }

        // -- images
        drawImage(image, ...args) {
            checkSource(image, "drawImage");
            const s = stateOf(this);
            const size = sourceSize(image);
            if (!size || !size[0] || !size[1]) return;
            let [sx, sy, sw, sh] = [0, 0, size[0], size[1]];
            let dx, dy, dw, dh;
            if (args.length === 2) [dx, dy, dw, dh] = [args[0], args[1], size[0], size[1]];
            else if (args.length === 4) [dx, dy, dw, dh] = args;
            else if (args.length === 8) [sx, sy, sw, sh, dx, dy, dw, dh] = args;
            else throw new TypeError(`Failed to execute 'drawImage' on 'CanvasRenderingContext2D': Valid arities are: [3, 5, 9], but ${args.length + 1} arguments provided.`);
            if (!finite(sx, sy, sw, sh, dx, dy, dw, dh)) return;
            const c = s.current;
            const params = floats([sx, sy, sw, sh, dx, dy, dw, dh, ...c.transform]);
            if (image instanceof ImageData) {
                const bytes = new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength).slice().buffer;
                __blitz_canvas_draw_image(s.node, null, bytes, image.width, image.height, params, c.globalAlpha, c.globalCompositeOperation, c.imageSmoothingEnabled);
            } else {
                __blitz_canvas_draw_image(s.node, sourceImage(image), null, 0, 0, params, c.globalAlpha, c.globalCompositeOperation, c.imageSmoothingEnabled);
            }
        }
        createImageData(a, b = undefined) {
            if (a instanceof ImageData) return new ImageData(a.width, a.height);
            const w = Math.abs(Math.trunc(Number(a))), h = Math.abs(Math.trunc(Number(b)));
            return new ImageData(w, h);
        }
        getImageData(x, y, w, h) {
            if (!finite(x, y, w, h)) throw new TypeError("Failed to execute 'getImageData': The provided double value is non-finite.");
            if (!Math.trunc(w) || !Math.trunc(h)) throw new DOMException(`Failed to execute 'getImageData': The source ${!Math.trunc(w) ? "width" : "height"} is 0.`, "IndexSizeError");
            if (w < 0) { x += w; w = -w; }
            if (h < 0) { y += h; h = -h; }
            w = Math.trunc(w); h = Math.trunc(h);
            const buffer = __blitz_canvas_get_image_data(stateOf(this).node, x, y, w, h);
            return new ImageData(new Uint8ClampedArray(buffer), w, h);
        }
        putImageData(image, dx, dy, dirtyX = 0, dirtyY = 0, dirtyW = undefined, dirtyH = undefined) {
            if (!(image instanceof ImageData)) throw new TypeError("Failed to execute 'putImageData': parameter 1 is not of type 'ImageData'.");
            const bytes = new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength).slice().buffer;
            __blitz_canvas_put_image_data(stateOf(this).node, bytes, image.width, image.height, Number(dx), Number(dy),
                Number(dirtyX), Number(dirtyY), dirtyW === undefined ? image.width : Number(dirtyW), dirtyH === undefined ? image.height : Number(dirtyH));
        }
    }
    // Plain properties that only need storing (no effect on drawing yet,
    // or used by text).
    for (const name of ["textAlign", "textBaseline", "direction", "letterSpacing", "wordSpacing", "fontKerning", "fontStretch",
        "fontVariantCaps", "textRendering", "imageSmoothingEnabled", "imageSmoothingQuality", "shadowBlur", "shadowOffsetX", "shadowOffsetY", "filter"]) {
        Object.defineProperty(CanvasRenderingContext2D.prototype, name, {
            get() { return stateOf(this).current[name]; },
            set(v) {
                const c = stateOf(this).current;
                if (typeof c[name] === "number") { v = Number(v); if (!Number.isFinite(v) || (name === "shadowBlur" && v < 0)) return; }
                else if (typeof c[name] === "boolean") v = Boolean(v);
                else v = String(v);
                c[name] = v;
            },
            enumerable: true,
            configurable: true,
        });
    }
    Object.assign(CanvasRenderingContext2D.prototype, pathMethods((ctx) => stateOf(ctx).path, (ctx) => stateOf(ctx).current.transform));

    const styleOut = (style) => (Array.isArray(style) ? serializeColor(style) : style);
    const setStyle = (s, name, value) => {
        if (value instanceof CanvasGradient || value instanceof CanvasPattern) s.current[name] = value;
        else {
            const c = parseColor(value);
            if (c) s.current[name] = c;
        }
    };
    const rectOps = (t, x, y, w, h) => {
        const p = [apply(t, x, y), apply(t, x + w, y), apply(t, x + w, y + h), apply(t, x, y + h)];
        return [0, ...p[0], 1, ...p[1], 1, ...p[2], 1, ...p[3], 4];
    };
    const draw = (s, _kind, ops, evenOdd) => {
        if (!ops.length) return;
        const c = s.current;
        const { paint, image } = paintOf(s, c.fillStyle, false);
        __blitz_canvas_fill(s.node, floats(ops), evenOdd, floats(paint), c.globalAlpha, c.globalCompositeOperation, image);
    };
    // `deviceSpace`: the context's own path (stored transformed) must be
    // brought back to user space, as the line width follows the transform.
    const drawStroke = (s, ops, deviceSpace) => {
        if (!ops.length) return;
        const c = s.current;
        let userOps = ops;
        if (deviceSpace) {
            const inv = invert(c.transform);
            if (!inv) return;
            userOps = transformOps(ops, inv);
        }
        const { paint, image } = paintOf(s, c.strokeStyle, true);
        __blitz_canvas_stroke(s.node, floats(userOps), floats(c.transform), floats(strokeParams(s)), floats(paint), c.globalAlpha, c.globalCompositeOperation, image);
    };
    const fontArg = (s) => ({ ...s.current.font, letterSpacing: parseFloat(s.current.letterSpacing) || 0 });
    const drawText = (s, text, x, y, maxWidth, fill) => {
        if (!finite(x, y)) return;
        const c = s.current;
        const rtl = c.direction === "rtl";
        const align = { left: 0, center: 0.5, right: 1, start: rtl ? 1 : 0, end: rtl ? 0 : 1 }[c.textAlign] ?? 0;
        const baseline = { alphabetic: 0, top: 1, hanging: 2, middle: 3, ideographic: 4, bottom: 5 }[c.textBaseline] ?? 0;
        const max = maxWidth === undefined ? NaN : Number(maxWidth);
        if (maxWidth !== undefined && !(max > 0)) return;
        const params = floats([x, y, align, baseline, max, ...c.transform, fill ? 1 : 0]);
        const { paint, image } = paintOf(s, fill ? c.fillStyle : c.strokeStyle, !fill);
        // Canvas text is one line: line breaks become spaces.
        const line = String(text).replace(/[\t\n\f\r]/g, " ");
        __blitz_canvas_text(s.node, line, fontArg(s), params, floats(strokeParams(s)), floats(paint), c.globalAlpha, c.globalCompositeOperation, image);
    };

    const contextFor = (canvas, attributes) => {
        let ctx = contexts.get(canvas);
        if (ctx) return ctx;
        ctx = new CanvasRenderingContext2D(internals);
        const width = canvas.width, height = canvas.height;
        internals.set(ctx, {
            canvas: backingOwner.get(canvas) ?? canvas,
            node: canvas,
            width,
            height,
            current: defaults(),
            stack: [],
            path: newPath(),
            attributes: { alpha: attributes?.alpha !== false, willReadFrequently: Boolean(attributes?.willReadFrequently) },
        });
        __blitz_canvas_init(canvas, width, height);
        contexts.set(canvas, ctx);
        return ctx;
    };
    // Setting width or height resets the bitmap and the context state.
    const resize = (canvas) => {
        const ctx = contexts.get(canvas);
        if (!ctx) return;
        const s = stateOf(ctx);
        s.width = canvas.width;
        s.height = canvas.height;
        s.current = defaults();
        s.stack = [];
        s.path = newPath();
        __blitz_canvas_init(canvas, s.width, s.height);
    };
    for (const name of ["width", "height"]) {
        const native = Object.getOwnPropertyDescriptor(elementProto, name);
        if (!native || !native.set) continue;
        Object.defineProperty(elementProto, name, {
            get: native.get,
            set(value) {
                native.set.call(this, value);
                if (isCanvas(this)) resize(this);
            },
            configurable: true,
            enumerable: native.enumerable,
        });
    }

    const base64 = (buffer) => {
        const bytes = new Uint8Array(buffer);
        let binary = "";
        for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
        return btoa(binary);
    };
    const pngOf = (canvas) => {
        contextFor(canvas);
        return __blitz_canvas_png(canvas);
    };
    Object.defineProperty(elementProto, "getContext", {
        value: function getContext(type, attributes = undefined) {
            if (!isCanvas(this)) return null;
            const kind = String(type);
            if (kind === "2d") return contextFor(this, attributes);
            return null;
        },
        writable: true,
        configurable: true,
    });
    Object.defineProperty(elementProto, "toDataURL", {
        value: function toDataURL() {
            if (!isCanvas(this)) return undefined;
            if (!this.width || !this.height) return "data:,";
            const png = pngOf(this);
            return png ? `data:image/png;base64,${base64(png)}` : "data:,";
        },
        writable: true,
        configurable: true,
    });
    Object.defineProperty(elementProto, "toBlob", {
        value: function toBlob(callback) {
            if (!isCanvas(this)) return undefined;
            if (typeof callback !== "function") throw new TypeError("Failed to execute 'toBlob': The callback provided as parameter 1 is not a function.");
            const png = this.width && this.height ? pngOf(this) : null;
            setTimeout(() => callback(png ? new Blob([png], { type: "image/png" }) : null), 0);
        },
        writable: true,
        configurable: true,
    });

    // ------------------------------------------- OffscreenCanvas, ImageBitmap
    // Backed by a detached <canvas> element.
    const backing = new WeakMap(); // OffscreenCanvas / ImageBitmap -> <canvas>
    const backingOwner = new WeakMap(); // <canvas> -> OffscreenCanvas
    class OffscreenCanvas extends EventTarget {
        constructor(width, height) {
            super();
            const canvas = document.createElement("canvas");
            canvas.width = Number(width) >>> 0;
            canvas.height = Number(height) >>> 0;
            backing.set(this, canvas);
            backingOwner.set(canvas, this);
        }
        get width() { return backing.get(this).width; }
        set width(v) { backing.get(this).width = v; }
        get height() { return backing.get(this).height; }
        set height(v) { backing.get(this).height = v; }
        getContext(type, attributes = undefined) {
            return String(type) === "2d" ? contextFor(backing.get(this), attributes) : null;
        }
        convertToBlob(options = undefined) {
            const canvas = backing.get(this);
            if (!canvas.width || !canvas.height) return Promise.reject(new DOMException("The canvas has no pixels.", "IndexSizeError"));
            return Promise.resolve(new Blob([pngOf(canvas)], { type: "image/png" }));
        }
        transferToImageBitmap() {
            const canvas = backing.get(this);
            const bitmap = makeBitmap(canvas, 0, 0, canvas.width, canvas.height);
            const ctx = contexts.get(canvas);
            if (ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
            return bitmap;
        }
    }
    class ImageBitmap {
        constructor(key) {
            if (key !== backing) throw new TypeError("Illegal constructor");
        }
        get width() { return backing.get(this)?.width ?? 0; }
        get height() { return backing.get(this)?.height ?? 0; }
        close() { backing.delete(this); }
    }
    const makeBitmap = (source, sx, sy, sw, sh) => {
        const canvas = document.createElement("canvas");
        canvas.width = sw;
        canvas.height = sh;
        const ctx = contextFor(canvas);
        if (source instanceof ImageData) ctx.putImageData(source, -sx, -sy);
        else ctx.drawImage(source, sx, sy, sw, sh, 0, 0, sw, sh);
        const bitmap = new ImageBitmap(backing);
        backing.set(bitmap, canvas);
        return bitmap;
    };
    globalThis.createImageBitmap = function createImageBitmap(image, ...args) {
        try {
            if (image instanceof Blob) {
                return Promise.reject(new DOMException("Decoding images from a Blob is not supported yet.", "InvalidStateError"));
            }
            checkSource(image, "createImageBitmap");
            const size = sourceSize(image);
            if (!size || !size[0] || !size[1]) return Promise.reject(new DOMException("The source image could not be decoded.", "InvalidStateError"));
            const [sx, sy, sw, sh] = args.length >= 4 ? args.slice(0, 4).map(Number) : [0, 0, size[0], size[1]];
            return Promise.resolve(makeBitmap(image, sx, sy, sw, sh));
        } catch (error) {
            return Promise.reject(error);
        }
    };

    for (const Class of [CanvasRenderingContext2D, Path2D, CanvasGradient, CanvasPattern, ImageData, TextMetrics, OffscreenCanvas, ImageBitmap]) {
        Object.defineProperty(Class.prototype, Symbol.toStringTag, { value: Class.name, configurable: true });
    }
    Object.assign(globalThis, {
        CanvasRenderingContext2D,
        OffscreenCanvasRenderingContext2D: CanvasRenderingContext2D,
        Path2D,
        CanvasGradient,
        CanvasPattern,
        ImageData,
        TextMetrics,
        OffscreenCanvas,
        ImageBitmap,
    });
})();
