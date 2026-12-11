    // Smaller DOM APIs, written on top of the native bindings.
    {
        const elementProto = Object.getPrototypeOf(document.createElement("div"));
        const nodeProto = Object.getPrototypeOf(elementProto);
        const textProto = Object.getPrototypeOf(document.createTextNode(""));
        const documentProto = Object.getPrototypeOf(document);
        const has = (proto, name) => Object.prototype.hasOwnProperty.call(proto, name);
        const method = (proto, name, fn) => {
            if (has(proto, name)) return;
            Object.defineProperty(proto, name, { value: fn, writable: true, configurable: true });
        };
        const getter = (proto, name, get, set) => {
            if (has(proto, name)) return;
            Object.defineProperty(proto, name, { get, set, configurable: true });
        };
        const syntaxError = (message) => new DOMException(message, "SyntaxError");

        // --- Node ---
        const positions = {
            DOCUMENT_POSITION_DISCONNECTED: 1,
            DOCUMENT_POSITION_PRECEDING: 2,
            DOCUMENT_POSITION_FOLLOWING: 4,
            DOCUMENT_POSITION_CONTAINS: 8,
            DOCUMENT_POSITION_CONTAINED_BY: 16,
            DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32,
        };
        for (const [name, value] of Object.entries(positions)) {
            if (!(name in Node)) Object.defineProperty(Node, name, { value });
            if (!(name in nodeProto)) Object.defineProperty(nodeProto, name, { value });
        }
        const ancestry = (node) => {
            const chain = [];
            for (let n = node; n; n = n.parentNode) chain.unshift(n);
            return chain;
        };
        method(nodeProto, "compareDocumentPosition", function compareDocumentPosition(other) {
            if (other === this) return 0;
            const mine = ancestry(this);
            const theirs = ancestry(other);
            if (mine[0] !== theirs[0]) {
                return positions.DOCUMENT_POSITION_DISCONNECTED
                    | positions.DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC
                    | positions.DOCUMENT_POSITION_FOLLOWING;
            }
            if (mine.includes(other)) {
                return positions.DOCUMENT_POSITION_CONTAINS | positions.DOCUMENT_POSITION_PRECEDING;
            }
            if (theirs.includes(this)) {
                return positions.DOCUMENT_POSITION_CONTAINED_BY | positions.DOCUMENT_POSITION_FOLLOWING;
            }
            let i = 0;
            while (mine[i] === theirs[i]) i++;
            const siblings = Array.from(mine[i - 1].childNodes);
            return siblings.indexOf(mine[i]) < siblings.indexOf(theirs[i])
                ? positions.DOCUMENT_POSITION_FOLLOWING
                : positions.DOCUMENT_POSITION_PRECEDING;
        });
        method(nodeProto, "getRootNode", function getRootNode() {
            let node = this;
            while (node.parentNode) node = node.parentNode;
            return node;
        });
        method(nodeProto, "isSameNode", function isSameNode(other) {
            return this === other;
        });
        method(nodeProto, "isEqualNode", function isEqualNode(other) {
            if (!other || other.nodeType !== this.nodeType) return false;
            if (this.nodeType === 1) return this.outerHTML === other.outerHTML;
            return this.nodeName === other.nodeName && this.nodeValue === other.nodeValue
                && this.textContent === other.textContent;
        });
        method(nodeProto, "normalize", function normalize() {
            let child = this.firstChild;
            while (child) {
                if (child.nodeType !== 3) {
                    if (child.nodeType === 1) child.normalize();
                    child = child.nextSibling;
                    continue;
                }
                // Merge the following text nodes into this one, then drop it if empty
                while (child.nextSibling && child.nextSibling.nodeType === 3) {
                    const next = child.nextSibling;
                    child.data += next.data;
                    next.remove();
                }
                const next = child.nextSibling;
                if (child.data === "") child.remove();
                child = next;
            }
        });
        method(nodeProto, "lookupNamespaceURI", function lookupNamespaceURI() {
            return this.namespaceURI ?? null;
        });
        getter(nodeProto, "baseURI", () => location.href);

        // --- Element ---
        const insertAt = (element, where, node) => {
            switch (String(where).toLowerCase()) {
                case "beforebegin":
                    if (!element.parentNode) return null;
                    element.parentNode.insertBefore(node, element);
                    return node;
                case "afterbegin":
                    element.insertBefore(node, element.firstChild);
                    return node;
                case "beforeend":
                    element.appendChild(node);
                    return node;
                case "afterend":
                    if (!element.parentNode) return null;
                    element.parentNode.insertBefore(node, element.nextSibling);
                    return node;
                default:
                    throw syntaxError(`The value provided ('${where}') is not one of 'beforeBegin', 'afterBegin', 'beforeEnd', or 'afterEnd'.`);
            }
        };
        method(elementProto, "insertAdjacentElement", function insertAdjacentElement(where, element) {
            return insertAt(this, where, element);
        });
        method(elementProto, "insertAdjacentText", function insertAdjacentText(where, text) {
            insertAt(this, where, document.createTextNode(String(text)));
        });
        method(elementProto, "insertAdjacentHTML", function insertAdjacentHTML(where, html) {
            const container = document.createElement("div");
            container.innerHTML = String(html);
            const fragment = document.createDocumentFragment();
            while (container.firstChild) fragment.appendChild(container.firstChild);
            insertAt(this, where, fragment);
        });
        method(elementProto, "toggleAttribute", function toggleAttribute(name, force) {
            const present = this.hasAttribute(name);
            const want = force === undefined ? !present : Boolean(force);
            if (want && !present) this.setAttribute(name, "");
            if (!want && present) this.removeAttribute(name);
            return want;
        });
        method(elementProto, "hasAttributes", function hasAttributes() {
            return this.getAttributeNames().length > 0;
        });
        // Namespaced attribute methods: namespaces are not modelled, so the
        // local (or qualified) name is used
        method(elementProto, "getAttributeNS", function getAttributeNS(_ns, name) {
            return this.getAttribute(name);
        });
        method(elementProto, "setAttributeNS", function setAttributeNS(_ns, name, value) {
            this.setAttribute(name, value);
        });
        method(elementProto, "removeAttributeNS", function removeAttributeNS(_ns, name) {
            this.removeAttribute(name);
        });
        method(elementProto, "hasAttributeNS", function hasAttributeNS(_ns, name) {
            return this.hasAttribute(name);
        });
        method(elementProto, "getAttributeNode", function getAttributeNode(name) {
            const value = this.getAttribute(name);
            if (value === null) return null;
            return { name: String(name).toLowerCase(), localName: String(name).toLowerCase(), value, specified: true, ownerElement: this, namespaceURI: null, prefix: null };
        });
        method(elementProto, "getElementsByTagNameNS", function getElementsByTagNameNS(_ns, name) {
            return this.getElementsByTagName(name);
        });
        // `click()`: dispatches a click. Checkboxes and radio buttons are
        // toggled, as their activation behaviour; links do not navigate.
        method(elementProto, "click", function click() {
            if (this.disabled) return;
            const isToggle = this.tagName === "INPUT" && (this.type === "checkbox" || this.type === "radio");
            const before = isToggle ? this.checked : undefined;
            if (isToggle) this.checked = this.type === "radio" ? true : !before;
            const proceed = this.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, composed: true }));
            if (isToggle) {
                if (!proceed) {
                    this.checked = before;
                } else if (before !== this.checked) {
                    this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
                    this.dispatchEvent(new Event("change", { bubbles: true }));
                }
            }
        });
        method(elementProto, "checkVisibility", function checkVisibility(options = {}) {
            if (!this.isConnected) return false;
            for (let el = this; el && el.nodeType === 1; el = el.parentNode) {
                const style = getComputedStyle(el);
                if (style.display === "none") return false;
                if (options.contentVisibilityAuto && style.contentVisibility === "hidden") return false;
                if ((options.opacityProperty || options.checkOpacity) && style.opacity === "0") return false;
            }
            if (options.visibilityProperty || options.checkVisibilityCSS) {
                if (getComputedStyle(this).visibility !== "visible") return false;
            }
            return true;
        });
        // Pointer capture is not modelled
        const capturedPointers = new WeakMap();
        method(elementProto, "setPointerCapture", function setPointerCapture(id) {
            compatUse("element.setPointerCapture");
            capturedPointers.set(this, id);
        });
        method(elementProto, "releasePointerCapture", function releasePointerCapture() {
            capturedPointers.delete(this);
        });
        method(elementProto, "hasPointerCapture", function hasPointerCapture(id) {
            return capturedPointers.get(this) === id;
        });
        method(elementProto, "requestFullscreen", function requestFullscreen() {
            compatUse("element.requestFullscreen");
            return Promise.reject(new TypeError("Fullscreen is not supported"));
        });
        getter(elementProto, "prefix", () => null);
        getter(elementProto, "shadowRoot", () => null);
        getter(elementProto, "assignedSlot", () => null);

        // `animate()`: the Web Animations API without interpolation. The
        // animation runs on a timer and, when it finishes, applies its last
        // keyframe if it fills forwards.
        class Animation extends EventTarget {
            #timer = null;
            #resolve;
            #reject;
            #finish;
            constructor(effect, timeline) {
                super();
                this.effect = effect ?? null;
                this.timeline = timeline ?? null;
                this.id = "";
                this.playState = "idle";
                this.pending = false;
                this.currentTime = null;
                this.startTime = null;
                this.playbackRate = 1;
                this.onfinish = null;
                this.oncancel = null;
                this.onremove = null;
                this.#newFinished();
            }
            #newFinished() {
                this.finished = new Promise((resolve, reject) => {
                    this.#resolve = resolve;
                    this.#reject = reject;
                });
                // An unhandled cancellation is not an error
                this.finished.catch(() => {});
            }
            static start(animation, duration, onFinish) {
                animation.#finish = onFinish;
                animation.play(duration);
            }
            play(duration) {
                if (this.playState === "finished") this.#newFinished();
                this.playState = "running";
                this.startTime = performance.now();
                this.currentTime = 0;
                clearTimeout(this.#timer);
                if (Number.isFinite(duration ?? this.effect?.duration ?? 0)) {
                    this.#timer = setTimeout(() => this.finish(), Math.max(0, duration ?? this.effect?.duration ?? 0));
                }
            }
            pause() {
                clearTimeout(this.#timer);
                if (this.playState === "running") this.playState = "paused";
            }
            finish() {
                clearTimeout(this.#timer);
                if (this.playState === "finished") return;
                this.playState = "finished";
                this.currentTime = this.effect?.duration ?? 0;
                this.#finish?.();
                this.#resolve(this);
                this.dispatchEvent(new Event("finish"));
            }
            cancel() {
                clearTimeout(this.#timer);
                if (this.playState === "idle") return;
                this.playState = "idle";
                this.currentTime = null;
                this.#reject(new DOMException("The user aborted a request.", "AbortError"));
                this.#newFinished();
                this.dispatchEvent(new Event("cancel"));
            }
            reverse() {}
            updatePlaybackRate(rate) {
                this.playbackRate = Number(rate);
            }
            persist() {}
            commitStyles() {
                this.#finish?.();
            }
        }
        const startAnimation = Animation.start;
        delete Animation.start;
        globalThis.Animation = Animation;
        const lastKeyframe = (keyframes) => {
            if (Array.isArray(keyframes)) return keyframes[keyframes.length - 1] ?? {};
            const frame = {};
            for (const [prop, value] of Object.entries(keyframes ?? {})) {
                frame[prop] = Array.isArray(value) ? value[value.length - 1] : value;
            }
            return frame;
        };
        const runningAnimations = new WeakMap();
        method(elementProto, "animate", function animate(keyframes, options) {
            compatUse("element.animate");
            const timing = typeof options === "number" ? { duration: options } : { ...(options ?? {}) };
            const duration = Number(timing.duration ?? 0) || 0;
            const iterations = timing.iterations === undefined ? 1 : Number(timing.iterations);
            const total = (Number(timing.delay ?? 0) || 0) + duration * iterations;
            const effect = { target: this, duration: total, getTiming: () => timing, getKeyframes: () => [].concat(keyframes ?? []) };
            const animation = new Animation(effect);
            if (timing.id) animation.id = String(timing.id);
            const fill = timing.fill ?? "auto";
            const element = this;
            const list = runningAnimations.get(element) ?? new Set();
            runningAnimations.set(element, list);
            list.add(animation);
            startAnimation(animation, total, () => {
                list.delete(animation);
                if (fill !== "forwards" && fill !== "both") return;
                for (const [prop, value] of Object.entries(lastKeyframe(keyframes))) {
                    if (prop === "offset" || prop === "easing" || prop === "composite") continue;
                    const name = prop === "cssFloat" ? "float" : prop;
                    if (name.startsWith("--")) element.style.setProperty(name, String(value));
                    else element.style[name] = String(value);
                }
            });
            return animation;
        });
        method(elementProto, "getAnimations", function getAnimations() {
            compatUse("getAnimations");
            return [...(runningAnimations.get(this) ?? [])];
        });
        method(documentProto, "getAnimations", function getAnimations() {
            compatUse("getAnimations");
            return [];
        });

        // --- Text ---
        getter(textProto, "length", function () {
            return this.data.length;
        });
        method(textProto, "substringData", function substringData(offset, count) {
            return this.data.substr(offset, count);
        });
        method(textProto, "appendData", function appendData(data) {
            this.data += String(data);
        });
        method(textProto, "insertData", function insertData(offset, data) {
            this.data = this.data.slice(0, offset) + String(data) + this.data.slice(offset);
        });
        method(textProto, "deleteData", function deleteData(offset, count) {
            this.data = this.data.slice(0, offset) + this.data.slice(offset + count);
        });
        method(textProto, "replaceData", function replaceData(offset, count, data) {
            this.data = this.data.slice(0, offset) + String(data) + this.data.slice(offset + count);
        });
        method(textProto, "splitText", function splitText(offset) {
            if (offset > this.data.length) {
                throw new DOMException("The offset is larger than the Text node's length.", "IndexSizeError");
            }
            const tail = document.createTextNode(this.data.slice(offset));
            this.data = this.data.slice(0, offset);
            if (this.parentNode) this.parentNode.insertBefore(tail, this.nextSibling);
            return tail;
        });
        getter(textProto, "wholeText", function () {
            let start = this;
            while (start.previousSibling && start.previousSibling.nodeType === 3) start = start.previousSibling;
            let text = "";
            for (let n = start; n && n.nodeType === 3; n = n.nextSibling) text += n.data;
            return text;
        });
        const elementSibling = (node, step) => {
            for (let n = node[step]; n; n = n[step]) if (n.nodeType === 1) return n;
            return null;
        };
        getter(textProto, "nextElementSibling", function () {
            return elementSibling(this, "nextSibling");
        });
        getter(textProto, "previousElementSibling", function () {
            return elementSibling(this, "previousSibling");
        });

        // --- Document ---
        const collection = (selector) => function () {
            return this.querySelectorAll(selector);
        };
        getter(documentProto, "forms", collection("form"));
        getter(documentProto, "images", collection("img"));
        getter(documentProto, "links", collection("a[href], area[href]"));
        getter(documentProto, "scripts", collection("script"));
        getter(documentProto, "embeds", collection("embed"));
        getter(documentProto, "plugins", collection("embed"));
        method(documentProto, "getElementsByName", function getElementsByName(name) {
            return this.querySelectorAll(`[name="${CSS.escape(String(name))}"]`);
        });
        method(documentProto, "importNode", function importNode(node, deep) {
            return node.cloneNode(Boolean(deep));
        });
        method(documentProto, "adoptNode", function adoptNode(node) {
            if (node.parentNode) node.parentNode.removeChild(node);
            return node;
        });
        getter(documentProto, "URL", () => location.href);
        getter(documentProto, "documentURI", () => location.href);
        getter(documentProto, "location", () => location);
        getter(documentProto, "domain", () => location.hostname);
        getter(documentProto, "referrer", () => "");
        getter(documentProto, "characterSet", () => "UTF-8");
        getter(documentProto, "charset", () => "UTF-8");
        getter(documentProto, "inputEncoding", () => "UTF-8");
        getter(documentProto, "compatMode", () => "CSS1Compat");
        getter(documentProto, "contentType", () => "text/html");
        getter(documentProto, "currentScript", () => __blitz_current_script());
        getter(documentProto, "fullscreenElement", () => null);
        getter(documentProto, "fullscreenEnabled", () => false);
        getter(documentProto, "pictureInPictureElement", () => null);
        getter(documentProto, "pointerLockElement", () => null);
        getter(documentProto, "dir",
            function () { return this.documentElement ? this.documentElement.getAttribute("dir") ?? "" : ""; },
            function (value) { if (this.documentElement) this.documentElement.setAttribute("dir", String(value)); });
        const loadedAt = new Date();
        getter(documentProto, "lastModified", () => {
            const pad = (n) => String(n).padStart(2, "0");
            const d = loadedAt;
            return `${pad(d.getMonth() + 1)}/${pad(d.getDate())}/${d.getFullYear()} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
        });
        method(documentProto, "exitFullscreen", function exitFullscreen() {
            return Promise.resolve();
        });
        method(documentProto, "execCommand", function execCommand() {
            compatUse("document.execCommand");
            return false;
        });
        method(documentProto, "queryCommandSupported", function queryCommandSupported() {
            compatUse("document.execCommand");
            return false;
        });
        getter(documentProto, "implementation", () => ({
            hasFeature: () => true,
        }));
        // `document.cookie`: an in-memory cookie jar (cookies are not sent
        // with requests). Attributes other than expiry are ignored.
        const cookies = new Map();
        getter(documentProto, "cookie",
            () => (compatUse("document.cookie"), [...cookies].map(([name, value]) => (name === "" ? value : `${name}=${value}`)).join("; ")),
            (value) => {
                compatUse("document.cookie");
                const [pair, ...attributes] = String(value).split(";");
                const eq = pair.indexOf("=");
                const name = (eq === -1 ? "" : pair.slice(0, eq)).trim();
                const cookieValue = (eq === -1 ? pair : pair.slice(eq + 1)).trim();
                const expired = attributes.some((attribute) => {
                    const [key, ...rest] = attribute.split("=");
                    const attrValue = rest.join("=").trim();
                    switch (key.trim().toLowerCase()) {
                        case "max-age": return Number(attrValue) <= 0;
                        case "expires": return Date.parse(attrValue) <= Date.now();
                        default: return false;
                    }
                });
                if (expired) cookies.delete(name);
                else cookies.set(name, cookieValue);
            });

        // `NodeFilter`, `TreeWalker` and `NodeIterator`
        const NodeFilter = {
            FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
            SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 0x1, SHOW_ATTRIBUTE: 0x2, SHOW_TEXT: 0x4,
            SHOW_CDATA_SECTION: 0x8, SHOW_PROCESSING_INSTRUCTION: 0x40, SHOW_COMMENT: 0x80,
            SHOW_DOCUMENT: 0x100, SHOW_DOCUMENT_TYPE: 0x200, SHOW_DOCUMENT_FRAGMENT: 0x400,
        };
        globalThis.NodeFilter = NodeFilter;
        const filterNode = (walker, node) => {
            if (!(walker.whatToShow & (1 << (node.nodeType - 1)))) return NodeFilter.FILTER_SKIP;
            const filter = walker.filter;
            if (!filter) return NodeFilter.FILTER_ACCEPT;
            return typeof filter === "function" ? filter(node) : filter.acceptNode(node);
        };
        class TreeWalker {
            constructor(root, whatToShow, filter) {
                this.root = root;
                this.whatToShow = whatToShow === undefined ? NodeFilter.SHOW_ALL : whatToShow >>> 0;
                this.filter = filter ?? null;
                this.currentNode = root;
            }
            parentNode() {
                for (let node = this.currentNode; node && node !== this.root;) {
                    node = node.parentNode;
                    if (node && filterNode(this, node) === NodeFilter.FILTER_ACCEPT) {
                        return (this.currentNode = node);
                    }
                }
                return null;
            }
            #child(first) {
                let node = first ? this.currentNode.firstChild : this.currentNode.lastChild;
                while (node) {
                    const result = filterNode(this, node);
                    if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                    const child = result === NodeFilter.FILTER_SKIP && (first ? node.firstChild : node.lastChild);
                    if (child) {
                        node = child;
                        continue;
                    }
                    while (node) {
                        const sibling = first ? node.nextSibling : node.previousSibling;
                        if (sibling) {
                            node = sibling;
                            break;
                        }
                        const parent = node.parentNode;
                        if (!parent || parent === this.root || parent === this.currentNode) return null;
                        node = parent;
                    }
                }
                return null;
            }
            firstChild() {
                return this.#child(true);
            }
            lastChild() {
                return this.#child(false);
            }
            #sibling(next) {
                let node = this.currentNode;
                if (node === this.root) return null;
                while (true) {
                    let sibling = next ? node.nextSibling : node.previousSibling;
                    while (sibling) {
                        node = sibling;
                        const result = filterNode(this, node);
                        if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                        sibling = next ? node.firstChild : node.lastChild;
                        if (result === NodeFilter.FILTER_REJECT || !sibling) {
                            sibling = next ? node.nextSibling : node.previousSibling;
                        }
                    }
                    node = node.parentNode;
                    if (!node || node === this.root) return null;
                    if (filterNode(this, node) === NodeFilter.FILTER_ACCEPT) return null;
                }
            }
            nextSibling() {
                return this.#sibling(true);
            }
            previousSibling() {
                return this.#sibling(false);
            }
            nextNode() {
                let node = this.currentNode;
                let result = NodeFilter.FILTER_ACCEPT;
                while (true) {
                    while (result !== NodeFilter.FILTER_REJECT && node.firstChild) {
                        node = node.firstChild;
                        result = filterNode(this, node);
                        if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                    }
                    let sibling = null;
                    for (let n = node; n && n !== this.root; n = n.parentNode) {
                        if (n.nextSibling) {
                            sibling = n.nextSibling;
                            break;
                        }
                    }
                    if (!sibling) return null;
                    node = sibling;
                    result = filterNode(this, node);
                    if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                }
            }
            previousNode() {
                let node = this.currentNode;
                while (node !== this.root) {
                    let sibling = node.previousSibling;
                    while (sibling) {
                        node = sibling;
                        let result = filterNode(this, node);
                        while (result !== NodeFilter.FILTER_REJECT && node.lastChild) {
                            node = node.lastChild;
                            result = filterNode(this, node);
                        }
                        if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                        sibling = node.previousSibling;
                    }
                    if (node === this.root || !node.parentNode) return null;
                    node = node.parentNode;
                    if (filterNode(this, node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                }
                return null;
            }
        }
        class NodeIterator {
            #walker;
            #started = false;
            constructor(root, whatToShow, filter) {
                this.#walker = new TreeWalker(root, whatToShow, filter);
                this.root = root;
                this.whatToShow = this.#walker.whatToShow;
                this.filter = this.#walker.filter;
                this.pointerBeforeReferenceNode = true;
            }
            get referenceNode() {
                return this.#walker.currentNode;
            }
            nextNode() {
                if (!this.#started) {
                    this.#started = true;
                    if (filterNode(this.#walker, this.root) === NodeFilter.FILTER_ACCEPT) return this.root;
                }
                return this.#walker.nextNode();
            }
            previousNode() {
                return this.#walker.previousNode();
            }
            detach() {}
        }
        globalThis.TreeWalker = TreeWalker;
        globalThis.NodeIterator = NodeIterator;
        method(documentProto, "createTreeWalker", function createTreeWalker(root, whatToShow, filter) {
            return new TreeWalker(root, whatToShow, filter);
        });
        method(documentProto, "createNodeIterator", function createNodeIterator(root, whatToShow, filter) {
            return new NodeIterator(root, whatToShow, filter);
        });

        // --- Forms: `submit()` skips the `submit` event, `requestSubmit()` fires it ---
        // (All elements share one prototype: only forms see these methods.)
        const formSubmit = function submit() {
            __blitz_submit_form(this, null);
        };
        const formRequestSubmit = function requestSubmit(submitter) {
            const event = new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter: submitter ?? null });
            if (this.dispatchEvent(event)) __blitz_submit_form(this, submitter ?? null);
        };
        for (const [name, fn] of [["submit", formSubmit], ["requestSubmit", formRequestSubmit]]) {
            Object.defineProperty(elementProto, name, {
                get() {
                    // On a prototype (`HTMLFormElement.prototype.requestSubmit`,
                    // a common feature check) there is no element to ask.
                    try {
                        return this.localName === "form" ? fn : undefined;
                    } catch (e) {
                        return fn;
                    }
                },
                configurable: true,
            });
        }

        // --- Window ---
        const define = (name, value) => {
            if (!(name in globalThis)) globalThis[name] = value;
        };
        // Dialogs: nobody can answer them
        define("alert", function alert() { compatUse("window.alert"); });
        define("confirm", function confirm() { compatUse("window.confirm"); return false; });
        define("prompt", function prompt() { compatUse("window.prompt"); return null; });
        define("print", function print() { compatUse("window.print"); });
        // A single-window browser: `window.open(url)` navigates this window
        define("open", function open(url) {
            compatUse("window.open");
            if (url !== undefined && url !== null && String(url) !== "") location.assign(url);
            return null;
        });
        define("close", function close() {});
        define("focus", function focus() {});
        define("blur", function blur() {});
        define("stop", function stop() {});
        define("name", "");
        define("closed", false);
        define("length", 0);
        define("frames", globalThis);
        define("origin", location.origin);
        define("isSecureContext",
            location.protocol === "https:" || location.protocol === "file:"
            || ["localhost", "127.0.0.1", "[::1]"].includes(location.hostname)
            || location.hostname.endsWith(".localhost"));
        define("crossOriginIsolated", false);
        define("reportError", function reportError(error) {
            queueMicrotask(() => {
                throw error;
            });
        });
        define("postMessage", function postMessage(message) {
            const data = structuredClone(message);
            setTimeout(() => {
                globalThis.dispatchEvent(new MessageEvent("message", { data, origin: location.origin, source: globalThis }));
            }, 0);
        });
        if (!("screen" in globalThis)) {
            const screen = {
                get width() { return innerWidth; },
                get height() { return innerHeight; },
                get availWidth() { return innerWidth; },
                get availHeight() { return innerHeight; },
                availLeft: 0,
                availTop: 0,
                colorDepth: 24,
                pixelDepth: 24,
                orientation: {
                    get type() { return innerWidth >= innerHeight ? "landscape-primary" : "portrait-primary"; },
                    get angle() { return 0; },
                    addEventListener() {},
                    removeEventListener() {},
                },
            };
            globalThis.screen = screen;
        }
        if (!("visualViewport" in globalThis)) {
            class VisualViewport extends EventTarget {
                get width() { return innerWidth; }
                get height() { return innerHeight; }
                get offsetLeft() { return 0; }
                get offsetTop() { return 0; }
                get pageLeft() { return scrollX; }
                get pageTop() { return scrollY; }
                get scale() { return 1; }
            }
            globalThis.visualViewport = new VisualViewport();
        }
        define("Image", function Image(width, height) {
            const img = document.createElement("img");
            if (width !== undefined) img.setAttribute("width", String(width));
            if (height !== undefined) img.setAttribute("height", String(height));
            return img;
        });
        define("Option", function Option(text = "", value, defaultSelected = false, selected = false) {
            const option = document.createElement("option");
            option.textContent = String(text);
            if (value !== undefined) option.setAttribute("value", String(value));
            if (defaultSelected) option.setAttribute("selected", "");
            if (selected) option.selected = true;
            return option;
        });
        define("XMLSerializer", class XMLSerializer {
            serializeToString(node) {
                if (node.nodeType === 9) return node.documentElement ? node.documentElement.outerHTML : "";
                if (node.nodeType === 1) return node.outerHTML;
                return node.textContent ?? "";
            }
        });
    }

    // `Blob`, `File`, `FileReader`, `FormData` and `Request`, kept in memory.
    // Blob contents are bytes. `network.js` replaces `Request`.
    {
        const encoder = new TextEncoder();
        const decoder = new TextDecoder();
        const blobBytes = new WeakMap();
        const toBytes = (part) => {
            if (part instanceof Blob) return blobBytes.get(part);
            if (part instanceof ArrayBuffer) return new Uint8Array(part);
            if (ArrayBuffer.isView(part)) return new Uint8Array(part.buffer, part.byteOffset, part.byteLength);
            return encoder.encode(String(part));
        };
        class Blob {
            #type;
            constructor(parts = [], options = {}) {
                const chunks = Array.from(parts, toBytes);
                const bytes = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
                let offset = 0;
                for (const chunk of chunks) {
                    bytes.set(chunk, offset);
                    offset += chunk.length;
                }
                blobBytes.set(this, bytes);
                this.#type = String(options.type ?? "").toLowerCase();
            }
            get size() {
                return blobBytes.get(this).length;
            }
            get type() {
                return this.#type;
            }
            slice(start = 0, end = this.size, type = "") {
                return new Blob([blobBytes.get(this).slice(start, end)], { type });
            }
            text() {
                return Promise.resolve(decoder.decode(blobBytes.get(this)));
            }
            arrayBuffer() {
                return Promise.resolve(blobBytes.get(this).slice().buffer);
            }
            bytes() {
                return Promise.resolve(blobBytes.get(this).slice());
            }
        }
        class File extends Blob {
            #name;
            #lastModified;
            constructor(parts, name, options = {}) {
                super(parts, options);
                this.#name = String(name);
                this.#lastModified = options.lastModified === undefined ? Date.now() : Number(options.lastModified);
            }
            get name() {
                return this.#name;
            }
            get lastModified() {
                return this.#lastModified;
            }
            get webkitRelativePath() {
                return "";
            }
        }
        class FileReader extends EventTarget {
            static EMPTY = 0;
            static LOADING = 1;
            static DONE = 2;
            constructor() {
                super();
                this.readyState = 0;
                this.result = null;
                this.error = null;
                for (const name of ["onloadstart", "onprogress", "onload", "onabort", "onerror", "onloadend"]) this[name] = null;
            }
            #read(blob, convert) {
                if (this.readyState === 1) {
                    throw new DOMException("The object is already busy reading Blobs.", "InvalidStateError");
                }
                this.readyState = 1;
                this.result = null;
                setTimeout(() => {
                    this.dispatchEvent(new ProgressEvent("loadstart"));
                    if (this.readyState !== 1) return;
                    this.result = convert(blobBytes.get(blob), blob);
                    this.readyState = 2;
                    const total = blob.size;
                    this.dispatchEvent(new ProgressEvent("progress", { lengthComputable: true, loaded: total, total }));
                    this.dispatchEvent(new ProgressEvent("load", { lengthComputable: true, loaded: total, total }));
                    this.dispatchEvent(new ProgressEvent("loadend", { lengthComputable: true, loaded: total, total }));
                }, 0);
            }
            readAsText(blob) {
                this.#read(blob, (bytes) => decoder.decode(bytes));
            }
            readAsArrayBuffer(blob) {
                this.#read(blob, (bytes) => bytes.slice().buffer);
            }
            readAsDataURL(blob) {
                this.#read(blob, (bytes, b) => {
                    let binary = "";
                    for (const byte of bytes) binary += String.fromCharCode(byte);
                    return `data:${b.type || "application/octet-stream"};base64,${btoa(binary)}`;
                });
            }
            readAsBinaryString(blob) {
                this.#read(blob, (bytes) => Array.from(bytes, (b) => String.fromCharCode(b)).join(""));
            }
            abort() {
                if (this.readyState !== 1) return;
                this.readyState = 2;
                this.result = null;
                this.dispatchEvent(new ProgressEvent("abort"));
                this.dispatchEvent(new ProgressEvent("loadend"));
            }
        }
        class FormData {
            #entries = [];
            constructor(form) {
                if (form === undefined) return;
                for (const field of form.querySelectorAll("input, select, textarea")) {
                    const name = field.getAttribute("name");
                    if (!name || field.disabled) continue;
                    const type = (field.getAttribute("type") || "").toLowerCase();
                    if ((type === "checkbox" || type === "radio") && !field.checked) continue;
                    if (["submit", "button", "reset", "image", "file"].includes(type)) continue;
                    if (field.tagName === "SELECT") {
                        for (const option of field.querySelectorAll("option")) {
                            if (option.selected || option.hasAttribute("selected")) {
                                this.append(name, option.getAttribute("value") ?? option.textContent);
                            }
                        }
                        continue;
                    }
                    this.append(name, field.value ?? "");
                }
            }
            #value(value, filename) {
                if (value instanceof Blob) {
                    if (filename !== undefined || !(value instanceof File)) {
                        return new File([value], filename ?? (value instanceof File ? value.name : "blob"), { type: value.type });
                    }
                    return value;
                }
                return String(value);
            }
            append(name, value, filename) {
                this.#entries.push([String(name), this.#value(value, filename)]);
            }
            set(name, value, filename) {
                name = String(name);
                const index = this.#entries.findIndex(([n]) => n === name);
                const entry = [name, this.#value(value, filename)];
                this.#entries = this.#entries.filter(([n]) => n !== name);
                this.#entries.splice(index === -1 ? this.#entries.length : index, 0, entry);
            }
            get(name) {
                const entry = this.#entries.find(([n]) => n === String(name));
                return entry ? entry[1] : null;
            }
            getAll(name) {
                return this.#entries.filter(([n]) => n === String(name)).map(([, v]) => v);
            }
            has(name) {
                return this.#entries.some(([n]) => n === String(name));
            }
            delete(name) {
                this.#entries = this.#entries.filter(([n]) => n !== String(name));
            }
            forEach(callback, thisArg) {
                for (const [name, value] of this) callback.call(thisArg, value, name, this);
            }
            *entries() {
                yield* this.#entries.map(([n, v]) => [n, v]);
            }
            *keys() {
                for (const [name] of this.#entries) yield name;
            }
            *values() {
                for (const [, value] of this.#entries) yield value;
            }
            [Symbol.iterator]() {
                return this.entries();
            }
        }
        class Request {
            #body;
            constructor(input, init = {}) {
                const source = input instanceof Request ? input : null;
                this.url = source ? source.url : new URL(String(input), location.href).href;
                this.method = String(init.method ?? source?.method ?? "GET").toUpperCase();
                this.headers = new Headers(init.headers ?? source?.headers);
                this.signal = init.signal ?? source?.signal ?? new AbortController().signal;
                this.credentials = init.credentials ?? source?.credentials ?? "same-origin";
                this.mode = init.mode ?? source?.mode ?? "cors";
                this.cache = init.cache ?? source?.cache ?? "default";
                this.redirect = init.redirect ?? source?.redirect ?? "follow";
                this.referrer = "about:client";
                this.integrity = init.integrity ?? "";
                this.keepalive = Boolean(init.keepalive);
                this.#body = init.body ?? null;
            }
            get body() {
                return this.#body;
            }
            clone() {
                return new Request(this, { body: this.#body });
            }
            text() {
                return Promise.resolve(this.#body === null ? "" : String(this.#body));
            }
            json() {
                return this.text().then(JSON.parse);
            }
        }
        globalThis.Blob ??= Blob;
        globalThis.File ??= File;
        globalThis.FileReader ??= FileReader;
        globalThis.FormData ??= FormData;
        globalThis.Request ??= Request;
        // For `network.js` and `platform.js` (which removes it)
        Object.defineProperty(globalThis, "__blitz_blob_bytes", {
            value: (blob) => blobBytes.get(blob),
            configurable: true,
        });
    }
