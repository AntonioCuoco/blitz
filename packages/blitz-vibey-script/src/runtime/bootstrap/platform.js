// Web platform APIs that sites call and that were missing, found by an
// inventory of the standard DOM/window members. Where Blitz cannot do the
// real thing (pointer lock, workers' threads...), the API behaves like a
// browser that is not allowed to, instead of being absent: a missing method
// throws "not a callable function" and stops the page's script.
(function () {
    const documentProto = Object.getPrototypeOf(document);
    const elementProto = document.documentElement ? Object.getPrototypeOf(document.documentElement) : null;
    const nodeProto = Object.getPrototypeOf(documentProto);
    const defineMethod = (target, name, fn) => {
        if (target && typeof target[name] !== "function") {
            Object.defineProperty(target, name, { value: fn, writable: true, configurable: true });
        }
    };
    const defineGlobal = (name, value) => {
        if (typeof globalThis[name] === "undefined") {
            Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
        }
    };

    // --- document.write / writeln / open / close ---------------------------
    // While a parser script runs, the written markup goes right after it
    // (scripts in it run before the next parser script, as they would in a
    // browser). Chrome ignores writes from asynchronous scripts, such as those
    // inserted by script; replacing the whole page would lose it, so writes
    // after loading are ignored with a warning too.
    const writeMarkup = (markup) => {
        const script = document.currentScript;
        if (!script || !__blitz_running_parser_script() || document.readyState === "complete") {
            console.warn("document.write() ignored: the document has finished loading");
            return;
        }
        const template = document.createElement("template");
        template.innerHTML = markup;
        const fragment = template.content;
        // innerHTML scripts never run: recreate them so that they do.
        for (const old of [...fragment.querySelectorAll("script")]) {
            const fresh = document.createElement("script");
            for (const name of old.getAttributeNames()) fresh.setAttribute(name, old.getAttribute(name));
            fresh.textContent = old.textContent;
            __blitz_mark_written_script(fresh);
            old.replaceWith(fresh);
        }
        const anchor = script.__blitzWriteAnchor && script.__blitzWriteAnchor.isConnected ? script.__blitzWriteAnchor : script;
        const nodes = [...fragment.childNodes];
        anchor.after(...nodes);
        if (nodes.length) script.__blitzWriteAnchor = nodes[nodes.length - 1];
    };
    defineMethod(documentProto, "write", function write(...parts) { writeMarkup(parts.join("")); });
    defineMethod(documentProto, "writeln", function writeln(...parts) { writeMarkup(parts.join("") + "\n"); });
    defineMethod(documentProto, "open", function open() { return this; });
    defineMethod(documentProto, "close", function close() {});

    // --- Range and document.createRange --------------------------------------
    // Boundary points (container + offset) with the operations libraries use:
    // createContextualFragment (Turbo, htmx, many UI kits), selecting nodes,
    // measuring them, inserting and removing content.
    if (typeof globalThis.Range === "undefined") {
        const lengthOf = (node) => (node.nodeType === 3 || node.nodeType === 8 ? node.data.length : node.childNodes.length);
        const indexOf = (node) => Array.prototype.indexOf.call(node.parentNode.childNodes, node);
        class AbstractRange {
            get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
        }
        class Range extends AbstractRange {
            constructor() {
                super();
                this.startContainer = document;
                this.startOffset = 0;
                this.endContainer = document;
                this.endOffset = 0;
            }
            get commonAncestorContainer() {
                let node = this.startContainer;
                while (node && !node.contains(this.endContainer)) node = node.parentNode;
                return node || document;
            }
            setStart(node, offset) { this.startContainer = node; this.startOffset = offset; if (this.#after(node, offset, this.endContainer, this.endOffset)) this.collapse(true); }
            setEnd(node, offset) { this.endContainer = node; this.endOffset = offset; if (this.#after(this.startContainer, this.startOffset, node, offset)) this.collapse(false); }
            setStartBefore(node) { this.setStart(node.parentNode, indexOf(node)); }
            setStartAfter(node) { this.setStart(node.parentNode, indexOf(node) + 1); }
            setEndBefore(node) { this.setEnd(node.parentNode, indexOf(node)); }
            setEndAfter(node) { this.setEnd(node.parentNode, indexOf(node) + 1); }
            selectNode(node) { this.setStartBefore(node); this.setEnd(node.parentNode, indexOf(node) + 1); }
            selectNodeContents(node) { this.startContainer = node; this.startOffset = 0; this.endContainer = node; this.endOffset = lengthOf(node); }
            collapse(toStart = false) {
                if (toStart) { this.endContainer = this.startContainer; this.endOffset = this.startOffset; }
                else { this.startContainer = this.endContainer; this.startOffset = this.endOffset; }
            }
            cloneRange() {
                const r = new Range();
                r.startContainer = this.startContainer; r.startOffset = this.startOffset;
                r.endContainer = this.endContainer; r.endOffset = this.endOffset;
                return r;
            }
            detach() {}
            // Whether (a, ao) is after (b, bo) in document order.
            #after(a, ao, b, bo) {
                if (a === b) return ao > bo;
                const position = a.compareDocumentPosition(b);
                return Boolean(position & Node.DOCUMENT_POSITION_PRECEDING);
            }
            // The child nodes wholly inside the range, when both ends share a container.
            #children() {
                if (this.startContainer !== this.endContainer || this.startContainer.nodeType === 3) return null;
                return [...this.startContainer.childNodes].slice(this.startOffset, this.endOffset);
            }
            createContextualFragment(markup) {
                const template = document.createElement("template");
                template.innerHTML = String(markup);
                const fragment = document.createDocumentFragment();
                // Unlike innerHTML, scripts in a contextual fragment run when inserted.
                for (const node of [...template.content.childNodes]) fragment.append(node);
                for (const old of [...fragment.querySelectorAll("script")]) {
                    const fresh = document.createElement("script");
                    for (const name of old.getAttributeNames()) fresh.setAttribute(name, old.getAttribute(name));
                    fresh.textContent = old.textContent;
                    // Made by the parser: not async unless it says so
                    __blitz_set_script_force_async(fresh, false);
                    old.replaceWith(fresh);
                }
                return fragment;
            }
            insertNode(node) {
                const container = this.startContainer;
                if (container.nodeType === 3) {
                    const rest = container.splitText(this.startOffset);
                    container.parentNode.insertBefore(node, rest);
                } else {
                    container.insertBefore(node, container.childNodes[this.startOffset] ?? null);
                }
            }
            #textSlice(remove) {
                const node = this.startContainer;
                const text = node.data.slice(this.startOffset, this.endOffset);
                if (remove) node.data = node.data.slice(0, this.startOffset) + node.data.slice(this.endOffset);
                return text;
            }
            deleteContents() {
                if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) { this.#textSlice(true); this.collapse(true); return; }
                const children = this.#children();
                if (children) { for (const child of children) child.remove(); this.collapse(true); }
            }
            extractContents() {
                const fragment = document.createDocumentFragment();
                if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) {
                    fragment.append(document.createTextNode(this.#textSlice(true)));
                    this.collapse(true);
                    return fragment;
                }
                const children = this.#children();
                if (children) { fragment.append(...children); this.collapse(true); }
                return fragment;
            }
            cloneContents() {
                const fragment = document.createDocumentFragment();
                if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) {
                    fragment.append(document.createTextNode(this.#textSlice(false)));
                    return fragment;
                }
                for (const child of this.#children() || []) fragment.append(child.cloneNode(true));
                return fragment;
            }
            surroundContents(parent) {
                const contents = this.extractContents();
                parent.append(contents);
                this.insertNode(parent);
                this.selectNode(parent);
            }
            #elements() {
                const children = this.#children();
                if (children) return children.filter((n) => n.nodeType === 1);
                const node = this.startContainer.nodeType === 1 ? this.startContainer : this.startContainer.parentNode;
                return node ? [node] : [];
            }
            getClientRects() {
                return this.#elements().map((el) => el.getBoundingClientRect());
            }
            getBoundingClientRect() {
                const rects = this.getClientRects();
                if (!rects.length) return new DOMRect(0, 0, 0, 0);
                const left = Math.min(...rects.map((r) => r.left)), top = Math.min(...rects.map((r) => r.top));
                const right = Math.max(...rects.map((r) => r.right)), bottom = Math.max(...rects.map((r) => r.bottom));
                return new DOMRect(left, top, right - left, bottom - top);
            }
            compareBoundaryPoints(how, other) {
                const pick = (r, start) => (start ? [r.startContainer, r.startOffset] : [r.endContainer, r.endOffset]);
                const [a, ao] = pick(this, how === 0 || how === 3);
                const [b, bo] = pick(other, how === 0 || how === 1);
                if (a === b && ao === bo) return 0;
                return this.#after(a, ao, b, bo) ? 1 : -1;
            }
            isPointInRange(node, offset) {
                return !this.#after(this.startContainer, this.startOffset, node, offset) && !this.#after(node, offset, this.endContainer, this.endOffset);
            }
            intersectsNode(node) {
                return this.commonAncestorContainer.contains(node) || node.contains(this.commonAncestorContainer);
            }
            toString() {
                if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) return this.#textSlice(false);
                return (this.#children() || []).map((n) => n.textContent).join("");
            }
        }
        for (const [name, value] of [["START_TO_START", 0], ["START_TO_END", 1], ["END_TO_END", 2], ["END_TO_START", 3]]) {
            Object.defineProperty(Range, name, { value });
            Object.defineProperty(Range.prototype, name, { value });
        }
        class StaticRange extends AbstractRange {
            constructor(init) {
                super();
                this.startContainer = init.startContainer; this.startOffset = init.startOffset;
                this.endContainer = init.endContainer; this.endOffset = init.endOffset;
            }
        }
        defineGlobal("AbstractRange", AbstractRange);
        defineGlobal("Range", Range);
        defineGlobal("StaticRange", StaticRange);
        defineMethod(documentProto, "createRange", function createRange() { return new Range(); });
    }
    defineMethod(documentProto, "caretRangeFromPoint", function caretRangeFromPoint(x, y) {
        const el = this.elementFromPoint(x, y);
        if (!el) return null;
        const range = this.createRange();
        range.selectNodeContents(el);
        range.collapse(true);
        return range;
    });
    defineMethod(documentProto, "caretPositionFromPoint", function caretPositionFromPoint(x, y) {
        const el = this.elementFromPoint(x, y);
        return el ? { offsetNode: el, offset: 0, getClientRect: () => el.getBoundingClientRect() } : null;
    });

    // --- Elements -------------------------------------------------------------
    if (elementProto) {
        defineMethod(elementProto, "scrollIntoViewIfNeeded", function scrollIntoViewIfNeeded() { this.scrollIntoView(); });
        defineMethod(elementProto, "moveBefore", function moveBefore(node, child) { return this.insertBefore(node, child); });
        defineMethod(elementProto, "getHTML", function getHTML() { return this.innerHTML; });
        defineMethod(elementProto, "setHTMLUnsafe", function setHTMLUnsafe(html) { this.innerHTML = html; });
        defineMethod(elementProto, "requestPointerLock", function requestPointerLock() {
            compatUse("element.requestPointerLock");
            return Promise.reject(new DOMException("Pointer lock is not available.", "NotSupportedError"));
        });
        defineMethod(elementProto, "setAttributeNode", function setAttributeNode(attr) {
            const old = this.getAttributeNode(attr.name);
            this.setAttribute(attr.name, attr.value);
            return old;
        });
        defineMethod(elementProto, "removeAttributeNode", function removeAttributeNode(attr) {
            this.removeAttribute(attr.name);
            return attr;
        });
        // `attributes` is live, as in browsers: one object per element whose
        // length and items follow the element's attributes. Code such as
        // `while (el.attributes.length) el.removeAttributeNode(el.attributes[0])`
        // (React, for <html>/<head>/<body>) looped forever on a snapshot.
        const nativeAttributes = Object.getOwnPropertyDescriptor(elementProto, "attributes");
        if (nativeAttributes && nativeAttributes.get) {
            const NamedNodeMap = globalThis.NamedNodeMap ?? class NamedNodeMap {
                constructor() { throw new TypeError("Illegal constructor"); }
            };
            globalThis.NamedNodeMap = NamedNodeMap;
            const maps = new WeakMap();
            const current = (el) => {
                const list = nativeAttributes.get.call(el);
                for (const attr of list) Object.defineProperty(attr, "ownerElement", { value: el, configurable: true });
                return list;
            };
            const isIndex = (key) => typeof key === "string" && /^(0|[1-9]\d*)$/.test(key);
            const methods = (el) => ({
                item: (i) => current(el)[Number(i) >>> 0] ?? null,
                getNamedItem: (name) => el.getAttributeNode(String(name)),
                getNamedItemNS: (_ns, name) => el.getAttributeNode(String(name)),
                setNamedItem: (attr) => el.setAttributeNode(attr),
                setNamedItemNS: (attr) => el.setAttributeNode(attr),
                removeNamedItem(name) {
                    const attr = el.getAttributeNode(String(name));
                    if (!attr) throw new DOMException(`Failed to execute 'removeNamedItem' on 'NamedNodeMap': No item with name '${name}' was found.`, "NotFoundError");
                    el.removeAttribute(String(name));
                    return attr;
                },
                removeNamedItemNS(_ns, name) { return this.removeNamedItem(name); },
            });
            Object.defineProperty(elementProto, "attributes", {
                get() {
                    let map = maps.get(this);
                    if (map) return map;
                    const el = this;
                    const own = methods(el);
                    map = new Proxy(Object.create(NamedNodeMap.prototype), {
                        get(target, key) {
                            if (key === "length") return current(el).length;
                            if (isIndex(key)) return current(el)[Number(key)];
                            if (key === Symbol.iterator) return function* () { yield* current(el); };
                            if (typeof key === "string" && Object.prototype.hasOwnProperty.call(own, key)) return own[key];
                            if (typeof key === "string" && !(key in target) && el.hasAttribute(key)) return el.getAttributeNode(key);
                            return Reflect.get(target, key);
                        },
                        has(target, key) {
                            if (key === "length") return true;
                            if (isIndex(key)) return Number(key) < current(el).length;
                            return Reflect.has(target, key);
                        },
                        ownKeys() {
                            return [...current(el).keys()].map(String);
                        },
                        getOwnPropertyDescriptor(target, key) {
                            if (isIndex(key)) {
                                const attr = current(el)[Number(key)];
                                return attr ? { value: attr, enumerable: true, configurable: true, writable: false } : undefined;
                            }
                            return undefined;
                        },
                    });
                    maps.set(this, map);
                    return map;
                },
                configurable: true,
                enumerable: true,
            });
        }
        // Popover API: show/hide by the `:popover-open` state, approximated
        // with an attribute, and the `toggle` event.
        const popoverToggle = (el, open) => {
            compatUse("popover");
            const was = el.hasAttribute("data-popover-open");
            if (was === open) return;
            if (open) el.setAttribute("data-popover-open", ""); else el.removeAttribute("data-popover-open");
            const ToggleEventCtor = globalThis.ToggleEvent || Event;
            el.dispatchEvent(new ToggleEventCtor("toggle", { oldState: was ? "open" : "closed", newState: open ? "open" : "closed" }));
        };
        defineMethod(elementProto, "showPopover", function showPopover() { popoverToggle(this, true); });
        defineMethod(elementProto, "hidePopover", function hidePopover() { popoverToggle(this, false); });
        defineMethod(elementProto, "togglePopover", function togglePopover(force) {
            const open = force === undefined ? !this.hasAttribute("data-popover-open") : Boolean(force);
            popoverToggle(this, open);
            return open;
        });
    }
    defineMethod(nodeProto, "isDefaultNamespace", function isDefaultNamespace(ns) {
        return (ns || null) === (this.lookupNamespaceURI ? this.lookupNamespaceURI(null) : null);
    });
    defineMethod(nodeProto, "lookupPrefix", function lookupPrefix() { return null; });
    defineMethod(documentProto, "createAttribute", function createAttribute(name) {
        return { name: String(name).toLowerCase(), localName: String(name).toLowerCase(), value: "", specified: true, ownerElement: null, namespaceURI: null, prefix: null };
    });
    defineMethod(documentProto, "queryCommandState", function queryCommandState() { compatUse("document.execCommand"); return false; });
    defineMethod(documentProto, "exitPointerLock", function exitPointerLock() {});
    defineMethod(documentProto, "hasStorageAccess", function hasStorageAccess() { return Promise.resolve(true); });
    defineMethod(documentProto, "requestStorageAccess", function requestStorageAccess() { return Promise.resolve(); });
    // View transitions: run the update at once, with the promises resolved.
    defineMethod(documentProto, "startViewTransition", function startViewTransition(update) {
        compatUse("document.startViewTransition");
        const callback = typeof update === "function" ? update : update && update.update;
        const done = Promise.resolve().then(() => (callback ? callback() : undefined));
        return {
            updateCallbackDone: done,
            ready: done.then(() => undefined),
            finished: done.then(() => undefined),
            skipTransition() {},
            types: new Set(),
        };
    });

    // --- Window -----------------------------------------------------------------
    defineMethod(globalThis, "moveTo", function moveTo() {});
    defineMethod(globalThis, "moveBy", function moveBy() {});
    defineMethod(globalThis, "resizeTo", function resizeTo() {});
    defineMethod(globalThis, "resizeBy", function resizeBy() {});
    defineMethod(globalThis, "find", function find() { return false; });
    defineMethod(globalThis, "createImageBitmap", function createImageBitmap() {
        return Promise.reject(new DOMException("Images cannot be decoded to bitmaps yet.", "InvalidStateError"));
    });

    // --- Blob URLs ----------------------------------------------------------------
    // URL.createObjectURL gives a `blob:` URL that fetch/XHR in this page can
    // read back (images and other resources cannot load it yet).
    const blobUrls = new Map();
    const blobBytes = globalThis.__blitz_blob_bytes;
    delete globalThis.__blitz_blob_bytes;
    if (typeof URL.createObjectURL !== "function") {
        URL.createObjectURL = function createObjectURL(object) {
            const url = `blob:${location.origin}/${crypto.randomUUID()}`;
            blobUrls.set(url, object);
            return url;
        };
        URL.revokeObjectURL = function revokeObjectURL(url) { blobUrls.delete(String(url)); };
        // Read by the script loader for `<script src="blob:...">` (bundlers
        // build workers and chunks this way).
        Object.defineProperty(globalThis, "__blitz_blob_text", {
            value(url) {
                const blob = blobUrls.get(String(url));
                const bytes = blob && typeof blobBytes === "function" ? blobBytes(blob) : null;
                return bytes ? new TextDecoder().decode(bytes) : null;
            },
            configurable: true,
        });
        const nativeFetch = globalThis.fetch;
        globalThis.fetch = function fetch(input, init) {
            const url = typeof input === "string" ? input : input && input.url;
            if (typeof url === "string" && url.startsWith("blob:")) {
                const blob = blobUrls.get(url);
                if (!blob) return Promise.reject(new TypeError("Failed to fetch"));
                return Promise.resolve(new Response(blob, { status: 200, headers: { "content-type": blob.type || "" } }));
            }
            return nativeFetch.call(this, input, init);
        };
    }

    // --- crypto.subtle.digest (SHA-1, SHA-256) ------------------------------------
    // Hashes for integrity checks, caching keys, PKCE. Other algorithms and
    // the rest of SubtleCrypto reject with NotSupportedError.
    if (globalThis.crypto && !crypto.subtle) {
        const rotr = (x, n) => (x >>> n) | (x << (32 - n));
        const rotl = (x, n) => (x << n) | (x >>> (32 - n));
        const pad = (bytes) => {
            const bitLength = bytes.length * 8;
            const total = (((bytes.length + 9 + 63) >> 6) << 6);
            const out = new Uint8Array(total);
            out.set(bytes);
            out[bytes.length] = 0x80;
            const view = new DataView(out.buffer);
            view.setUint32(total - 4, bitLength >>> 0);
            view.setUint32(total - 8, Math.floor(bitLength / 0x100000000));
            return view;
        };
        const K256 = new Uint32Array([
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
            0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
            0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
            0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ]);
        const sha256 = (bytes) => {
            const view = pad(bytes);
            const h = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]);
            const w = new Uint32Array(64);
            for (let off = 0; off < view.byteLength; off += 64) {
                for (let i = 0; i < 16; i++) w[i] = view.getUint32(off + i * 4);
                for (let i = 16; i < 64; i++) {
                    const s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >>> 3);
                    const s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >>> 10);
                    w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
                }
                let [a, b, c, d, e, f, g, hh] = h;
                for (let i = 0; i < 64; i++) {
                    const t1 = (hh + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + K256[i] + w[i]) >>> 0;
                    const t2 = ((rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) >>> 0;
                    hh = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
                }
                h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
            }
            const out = new DataView(new ArrayBuffer(32));
            h.forEach((v, i) => out.setUint32(i * 4, v));
            return out.buffer;
        };
        const sha1 = (bytes) => {
            const view = pad(bytes);
            const h = new Uint32Array([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0]);
            const w = new Uint32Array(80);
            for (let off = 0; off < view.byteLength; off += 64) {
                for (let i = 0; i < 16; i++) w[i] = view.getUint32(off + i * 4);
                for (let i = 16; i < 80; i++) w[i] = rotl(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
                let [a, b, c, d, e] = h;
                for (let i = 0; i < 80; i++) {
                    const [f, k] = i < 20 ? [(b & c) | (~b & d), 0x5a827999] : i < 40 ? [b ^ c ^ d, 0x6ed9eba1] : i < 60 ? [(b & c) | (b & d) | (c & d), 0x8f1bbcdc] : [b ^ c ^ d, 0xca62c1d6];
                    const t = (rotl(a, 5) + f + e + k + w[i]) >>> 0;
                    e = d; d = c; c = rotl(b, 30) >>> 0; b = a; a = t;
                }
                h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e;
            }
            const out = new DataView(new ArrayBuffer(20));
            h.forEach((v, i) => out.setUint32(i * 4, v));
            return out.buffer;
        };
        const toBytes = (data) => {
            if (data instanceof ArrayBuffer) return new Uint8Array(data);
            if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
            throw new TypeError("digest: data must be an ArrayBuffer or a view");
        };
        const unsupported = (what) => () => (compatUse("crypto.subtle"), Promise.reject(new DOMException(`${what} is not supported`, "NotSupportedError")));
        const subtle = {
            digest(algorithm, data) {
                compatUse("crypto.subtle");
                const name = String(typeof algorithm === "string" ? algorithm : algorithm && algorithm.name).toUpperCase();
                try {
                    const bytes = toBytes(data);
                    if (name === "SHA-256") return Promise.resolve(sha256(bytes));
                    if (name === "SHA-1") return Promise.resolve(sha1(bytes));
                } catch (e) {
                    return Promise.reject(e);
                }
                return Promise.reject(new DOMException(`Unrecognized algorithm name: ${name}`, "NotSupportedError"));
            },
        };
        for (const name of ["encrypt", "decrypt", "sign", "verify", "generateKey", "deriveKey", "deriveBits", "importKey", "exportKey", "wrapKey", "unwrapKey"]) {
            subtle[name] = unsupported(`crypto.subtle.${name}`);
        }
        Object.defineProperty(crypto, "subtle", { value: subtle, configurable: true });
    }

    // --- Error.captureStackTrace (V8) -------------------------------------------
    // Libraries create custom errors with it; it sets `stack` on the object.
    if (typeof Error.captureStackTrace !== "function") {
        Error.captureStackTrace = function captureStackTrace(target) {
            if (target !== null && typeof target === "object") {
                const stack = new Error().stack;
                Object.defineProperty(target, "stack", { value: stack, writable: true, configurable: true });
            }
        };
        if (Error.stackTraceLimit === undefined) Error.stackTraceLimit = 10;
    }

    // --- Array.fromAsync ----------------------------------------------------------
    if (typeof Array.fromAsync !== "function") {
        Array.fromAsync = async function fromAsync(items, mapFn, thisArg) {
            const out = [];
            let i = 0;
            if (items && typeof items[Symbol.asyncIterator] === "function") {
                for await (const item of items) out.push(mapFn ? await mapFn.call(thisArg, item, i++) : item);
            } else {
                for (const item of Array.from(items)) out.push(mapFn ? await mapFn.call(thisArg, await item, i++) : await item);
            }
            return out;
        };
    }

    // --- scheduler (Prioritized Task Scheduling) ----------------------------------
    if (typeof globalThis.scheduler === "undefined") {
        defineGlobal("scheduler", {
            postTask(callback, options = {}) {
                compatUse("scheduler.postTask");
                return new Promise((resolve, reject) => {
                    setTimeout(() => {
                        if (options.signal && options.signal.aborted) return reject(options.signal.reason);
                        try { resolve(callback()); } catch (e) { reject(e); }
                    }, Number(options.delay) || 0);
                });
            },
            yield() { return new Promise((resolve) => setTimeout(resolve, 0)); },
        });
    }

    // --- Trusted Types ---------------------------------------------------------------
    // Policies pass values through: Blitz does not enforce trusted types.
    if (typeof globalThis.trustedTypes === "undefined") {
        const policies = new Map();
        defineGlobal("trustedTypes", {
            createPolicy(name, rules = {}) {
                compatUse("trustedTypes");
                const policy = {
                    name,
                    createHTML: (s, ...a) => (rules.createHTML ? rules.createHTML(s, ...a) : s),
                    createScript: (s, ...a) => (rules.createScript ? rules.createScript(s, ...a) : s),
                    createScriptURL: (s, ...a) => (rules.createScriptURL ? rules.createScriptURL(s, ...a) : s),
                };
                policies.set(name, policy);
                return policy;
            },
            getPolicyNames: () => [...policies.keys()],
            isHTML: () => false,
            isScript: () => false,
            isScriptURL: () => false,
            emptyHTML: "",
            emptyScript: "",
            defaultPolicy: null,
        });
    }

    // --- Event constructors -----------------------------------------------------------
    // Interfaces sites construct or test with instanceof. Each keeps its init
    // dictionary's members, like the real ones.
    const eventInterfaces = {
        AnimationEvent: ["animationName", "elapsedTime", "pseudoElement"],
        TransitionEvent: ["propertyName", "elapsedTime", "pseudoElement"],
        StorageEvent: ["key", "oldValue", "newValue", "url", "storageArea"],
        PageTransitionEvent: ["persisted"],
        PromiseRejectionEvent: ["promise", "reason"],
        ToggleEvent: ["oldState", "newState"],
        BeforeUnloadEvent: ["returnValue"],
        FormDataEvent: ["formData"],
        SecurityPolicyViolationEvent: ["violatedDirective", "effectiveDirective", "blockedURI", "sourceFile"],
        ClipboardEvent: ["clipboardData"],
        CompositionEvent: ["data"],
        DragEvent: ["dataTransfer"],
        TouchEvent: ["touches", "targetTouches", "changedTouches", "altKey", "ctrlKey", "metaKey", "shiftKey"],
        GamepadEvent: ["gamepad"],
        DeviceOrientationEvent: ["alpha", "beta", "gamma", "absolute"],
        DeviceMotionEvent: ["acceleration", "accelerationIncludingGravity", "rotationRate", "interval"],
    };
    const defaults = { touches: [], targetTouches: [], changedTouches: [], elapsedTime: 0, pseudoElement: "", persisted: false };
    for (const [name, members] of Object.entries(eventInterfaces)) {
        if (typeof globalThis[name] !== "undefined") continue;
        const Base = ["CompositionEvent", "TouchEvent"].includes(name) && typeof UIEvent === "function" ? UIEvent
            : name === "DragEvent" && typeof MouseEvent === "function" ? MouseEvent : Event;
        const ctor = {
            [name]: class extends Base {
                constructor(type, init = {}) {
                    super(type, init);
                    for (const member of members) {
                        const value = member in init ? init[member] : member in defaults ? defaults[member] : null;
                        Object.defineProperty(this, member, { value, enumerable: true, configurable: true });
                    }
                }
            },
        }[name];
        defineGlobal(name, ctor);
    }

    // btoa/atob convert their argument to a string first (btoa(new
    // Uint32Array(5)) is valid: Vercel makes session ids this way); the
    // boa_runtime versions accepted strings only.
    for (const name of ["btoa", "atob"]) {
        const native = globalThis[name];
        if (typeof native !== "function") continue;
        const wrapped = {
            [name](data) {
                if (arguments.length === 0) throw new TypeError(`Failed to execute '${name}' on 'Window': 1 argument required, but only 0 present.`);
                return native(String(data));
            },
        }[name];
        Object.defineProperty(globalThis, name, { value: wrapped, writable: true, configurable: true, enumerable: true });
    }

    // console.error/warn with an Error also print its stack, as browser
    // consoles do (sites such as React report caught errors this way).
    if (globalThis.console) {
        for (const level of ["error", "warn"]) {
            const original = console[level];
            if (typeof original !== "function") continue;
            console[level] = function (...args) {
                const stacks = [];
                for (const arg of args) {
                    if (arg instanceof Error && typeof arg.stack === "string" && arg.stack.trim()) stacks.push(arg.stack.replace(/\s+$/, ""));
                }
                return stacks.length ? original.call(this, ...args, "\n" + stacks.join("\n")) : original.apply(this, args);
            };
        }
    }
})();
