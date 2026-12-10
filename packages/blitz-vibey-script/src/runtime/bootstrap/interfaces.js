    // DOM interface objects (`Node`, `Element`, ...) wired up to the native
    // wrapper prototypes so that constants and `instanceof` checks work.
    const makeInterface = (name, proto) => {
        const iface = function () {
            throw new TypeError(`Failed to construct '${name}': Illegal constructor`);
        };
        Object.defineProperty(iface, "name", { value: name, configurable: true });
        iface.prototype = proto;
        Object.defineProperty(proto, "constructor", {
            value: iface,
            writable: true,
            configurable: true,
        });
        return iface;
    };

    const documentProto = Object.getPrototypeOf(document);
    const nodeProto = Object.getPrototypeOf(documentProto);
    globalThis.Node = makeInterface("Node", nodeProto);
    // `Object.prototype.toString` names for the other nodes (elements have
    // their own below) and for the window.
    Object.defineProperty(nodeProto, Symbol.toStringTag, {
        configurable: true,
        get() {
            let type;
            try {
                type = this && this.nodeType;
            } catch (e) {
                return (this.constructor && this.constructor.name) || "Node";
            }
            switch (type) {
                case 3: return "Text";
                case 4: return "CDATASection";
                case 7: return "ProcessingInstruction";
                case 8: return "Comment";
                case 9: return "HTMLDocument";
                case 10: return "DocumentType";
                case 11: return "DocumentFragment";
                default: return "Node";
            }
        },
    });
    if (!Object.prototype.hasOwnProperty.call(globalThis, Symbol.toStringTag)) {
        Object.defineProperty(globalThis, Symbol.toStringTag, { value: "Window", configurable: true });
    }
    // DOM collections are arrays here; `NodeList`/`HTMLCollection` exist for
    // `instanceof` and for polyfills that patch their prototypes.
    for (const [name, test] of [
        ["NodeList", (v) => Array.isArray(v) && v.every((n) => n instanceof Node)],
        ["HTMLCollection", (v) => Array.isArray(v) && v.every((n) => n instanceof Element)],
    ]) {
        if (typeof globalThis[name] === "undefined") {
            const iface = makeInterface(name, Object.create(Array.prototype));
            Object.defineProperty(iface, Symbol.hasInstance, { value: test, configurable: true });
            globalThis[name] = iface;
        }
    }
    if (typeof globalThis.DocumentType === "undefined") {
        const iface = makeInterface("DocumentType", Object.create(nodeProto));
        Object.defineProperty(iface, Symbol.hasInstance, {
            value: (v) => {
                try {
                    return v instanceof Node && v.nodeType === 10;
                } catch (e) {
                    return false;
                }
            },
            configurable: true,
        });
        globalThis.DocumentType = iface;
    }
    globalThis.Document = makeInterface("Document", documentProto);
    globalThis.HTMLDocument = globalThis.Document;

    // Stub constructors for interfaces referenced by `instanceof` probes
    // (e.g. React probes `x instanceof HTMLInputElement`); without them such
    // probes throw "right-hand side of 'instanceof' is not an object". All
    // blitz-vibey-script elements share a single prototype, so tag-specific
    // interfaces cannot be truthfully modelled: these always answer false.
    // `Window`: the global object's interface (`window instanceof Window`).
    // Feature-detection code (and WPT's idlharness) uses `'Window' in self`
    // to tell a window global from a worker or ShadowRealm global.
    if (typeof globalThis.Window === "undefined") {
        const windowProto = Object.create(Object.getPrototypeOf(globalThis));
        Object.setPrototypeOf(globalThis, windowProto);
        globalThis.Window = makeInterface("Window", windowProto);
    }

    // Node interfaces that can be constructed (`new Text("x")`,
    // `new DocumentFragment()`), with `instanceof` answered from nodeType.
    const nodeInterface = (name, types, create) => {
        const iface = function (...args) {
            if (!new.target || !create) throw new TypeError(`Failed to construct '${name}': Illegal constructor`);
            return create(...args);
        };
        Object.defineProperty(iface, "name", { value: name, configurable: true });
        iface.prototype = Object.create(nodeProto);
        Object.defineProperty(iface.prototype, "constructor", { value: iface, writable: true, configurable: true });
        Object.defineProperty(iface, Symbol.hasInstance, {
            value: (value) => {
                if (!(value instanceof Node)) return false;
                try {
                    return types.includes(value.nodeType);
                } catch (e) {
                    return false;
                }
            },
            configurable: true,
        });
        return iface;
    };
    globalThis.CharacterData = nodeInterface("CharacterData", [3, 4, 7, 8], null);
    globalThis.Text = nodeInterface("Text", [3, 4], (data = "") => document.createTextNode(String(data)));
    globalThis.CDATASection = nodeInterface("CDATASection", [4], null);
    globalThis.Comment = nodeInterface("Comment", [8], (data = "") => document.createComment(String(data)));
    globalThis.DocumentFragment = nodeInterface("DocumentFragment", [11], () => document.createDocumentFragment());

    for (const name of [
        "EventTarget",
        "Event", "CustomEvent", "UIEvent", "MouseEvent", "PointerEvent",
        "KeyboardEvent", "InputEvent", "FocusEvent",
    ]) {
        if (typeof globalThis[name] === "undefined") {
            globalThis[name] = makeInterface(name, {});
        }
    }
    if (document.documentElement) {
        const elementProto = Object.getPrototypeOf(document.documentElement);
        globalThis.Element = makeInterface("Element", elementProto);
        globalThis.HTMLElement = globalThis.Element;

        // Tag-specific interfaces (`HTMLDivElement`, `HTMLFormElement`,
        // `SVGSVGElement`...). All elements share one native prototype, so
        // `instanceof` is answered from the element's tag and namespace
        // (`Symbol.hasInstance`) rather than from the prototype chain. Each
        // interface's `prototype` inherits from the element prototype, so
        // patching or reading it (polyfills, frameworks) does not throw.
        const HTML_NS = "http://www.w3.org/1999/xhtml";
        const SVG_NS = "http://www.w3.org/2000/svg";
        const tagInterface = (name, namespace, tags) => {
            const set = tags && new Set(tags);
            const iface = makeInterface(name, Object.create(elementProto));
            Object.defineProperty(iface, Symbol.hasInstance, {
                value: (value) => {
                    if (!(value instanceof Element)) return false;
                    // Prototypes inherit from Element but are not elements.
                    try {
                        return (namespace === null || value.namespaceURI === namespace) && (!set || set.has(value.localName));
                    } catch (e) {
                        return false;
                    }
                },
                configurable: true,
            });
            return iface;
        };
        const htmlInterfaces = {
            HTMLAnchorElement: ["a"], HTMLAreaElement: ["area"], HTMLAudioElement: ["audio"],
            HTMLBRElement: ["br"], HTMLBaseElement: ["base"], HTMLBodyElement: ["body"],
            HTMLButtonElement: ["button"], HTMLCanvasElement: ["canvas"], HTMLDListElement: ["dl"],
            HTMLDataElement: ["data"], HTMLDataListElement: ["datalist"], HTMLDetailsElement: ["details"],
            HTMLDialogElement: ["dialog"], HTMLDivElement: ["div"], HTMLEmbedElement: ["embed"],
            HTMLFieldSetElement: ["fieldset"], HTMLFormElement: ["form"], HTMLHRElement: ["hr"],
            HTMLHeadElement: ["head"], HTMLHeadingElement: ["h1", "h2", "h3", "h4", "h5", "h6"],
            HTMLHtmlElement: ["html"], HTMLIFrameElement: ["iframe"], HTMLImageElement: ["img"],
            HTMLInputElement: ["input"], HTMLLIElement: ["li"], HTMLLabelElement: ["label"],
            HTMLLegendElement: ["legend"], HTMLLinkElement: ["link"], HTMLMapElement: ["map"],
            HTMLMediaElement: ["audio", "video"], HTMLMenuElement: ["menu"], HTMLMetaElement: ["meta"],
            HTMLMeterElement: ["meter"], HTMLModElement: ["ins", "del"], HTMLOListElement: ["ol"],
            HTMLObjectElement: ["object"], HTMLOptGroupElement: ["optgroup"], HTMLOptionElement: ["option"],
            HTMLOutputElement: ["output"], HTMLParagraphElement: ["p"], HTMLPictureElement: ["picture"],
            HTMLPreElement: ["pre", "listing", "xmp"], HTMLProgressElement: ["progress"],
            HTMLQuoteElement: ["q", "blockquote"], HTMLScriptElement: ["script"], HTMLSelectElement: ["select"],
            HTMLSlotElement: ["slot"], HTMLSourceElement: ["source"], HTMLSpanElement: ["span"],
            HTMLStyleElement: ["style"], HTMLTableCaptionElement: ["caption"], HTMLTableCellElement: ["td", "th"],
            HTMLTableColElement: ["col", "colgroup"], HTMLTableElement: ["table"], HTMLTableRowElement: ["tr"],
            HTMLTableSectionElement: ["thead", "tbody", "tfoot"], HTMLTemplateElement: ["template"],
            HTMLTextAreaElement: ["textarea"], HTMLTimeElement: ["time"], HTMLTitleElement: ["title"],
            HTMLTrackElement: ["track"], HTMLUListElement: ["ul"], HTMLVideoElement: ["video"],
        };
        for (const [name, tags] of Object.entries(htmlInterfaces)) {
            if (typeof globalThis[name] === "undefined" || !globalThis[name][Symbol.hasInstance]) {
                globalThis[name] = tagInterface(name, HTML_NS, tags);
            }
        }
        const svgInterfaces = {
            SVGElement: null, SVGGraphicsElement: null, SVGSVGElement: ["svg"], SVGGElement: ["g"],
            SVGPathElement: ["path"], SVGCircleElement: ["circle"], SVGRectElement: ["rect"],
            SVGLineElement: ["line"], SVGPolygonElement: ["polygon"], SVGPolylineElement: ["polyline"],
            SVGEllipseElement: ["ellipse"], SVGTextElement: ["text"], SVGUseElement: ["use"],
            SVGImageElement: ["image"], SVGDefsElement: ["defs"], SVGSymbolElement: ["symbol"],
            SVGForeignObjectElement: ["foreignObject"],
        };
        for (const [name, tags] of Object.entries(svgInterfaces)) {
            globalThis[name] = tagInterface(name, SVG_NS, tags);
        }

        // `Object.prototype.toString` names, as browsers give them
        // (`[object HTMLDivElement]`). Libraries tell DOM objects from plain
        // ones this way: Vue's `reactive()` wraps anything reported as a plain
        // `[object Object]` in a Proxy, and DOM methods called on that Proxy
        // fail ("`this` is not a DOM node").
        const tagNames = new Map();
        for (const [name, tags] of Object.entries(htmlInterfaces)) {
            if (name === "HTMLMediaElement") continue;
            for (const tag of tags) tagNames.set(tag, name);
        }
        const svgNames = new Map();
        for (const [name, tags] of Object.entries(svgInterfaces)) {
            for (const tag of tags || []) svgNames.set(tag, name);
        }
        // Prototypes that inherit from elements (`class X extends HTMLElement`,
        // the interfaces' own prototypes) are not nodes: they report their
        // constructor's name, as in browsers, instead of reading node data.
        const notANode = (value) => {
            try {
                value.nodeType;
                return false;
            } catch (e) {
                return true;
            }
        };
        Object.defineProperty(elementProto, Symbol.toStringTag, {
            configurable: true,
            get() {
                if (this === elementProto) return "Element";
                if (notANode(this)) return (this.constructor && this.constructor.name) || "HTMLElement";
                if (this.localName === "#document-fragment") return "DocumentFragment";
                if (this.namespaceURI === SVG_NS) return svgNames.get(this.localName) || "SVGElement";
                if (this.namespaceURI !== HTML_NS) return "Element";
                const name = tagNames.get(this.localName);
                if (name) return name;
                return this.localName && this.localName.includes("-") ? "HTMLElement" : "HTMLUnknownElement";
            },
        });

        // `classList` (DOMTokenList), backed by the `class` attribute
        Object.defineProperty(elementProto, "classList", {
            configurable: true,
            get() {
                const el = this;
                const classes = () =>
                    (el.getAttribute("class") || "").split(/\s+/).filter(Boolean);
                const write = (list) => el.setAttribute("class", list.join(" "));
                return {
                    add(...names) {
                        const list = classes();
                        for (const name of names.map(String)) {
                            if (!list.includes(name)) list.push(name);
                        }
                        write(list);
                    },
                    remove(...names) {
                        const removed = names.map(String);
                        write(classes().filter((name) => !removed.includes(name)));
                    },
                    toggle(name, force) {
                        name = String(name);
                        const list = classes();
                        const has = list.includes(name);
                        const shouldHave = force !== undefined ? Boolean(force) : !has;
                        if (shouldHave && !has) list.push(name);
                        if (!shouldHave && has) list.splice(list.indexOf(name), 1);
                        write(list);
                        return shouldHave;
                    },
                    replace(token, newToken) {
                        token = String(token);
                        newToken = String(newToken);
                        const list = classes();
                        if (!list.includes(token)) return false;
                        const first = list.findIndex((name) => name === token || name === newToken);
                        write(list.flatMap((name, index) => {
                            if (index === first) return [newToken];
                            return name === token || name === newToken ? [] : [name];
                        }));
                        return true;
                    },
                    contains(name) {
                        return classes().includes(String(name));
                    },
                    item(index) {
                        return classes()[index] ?? null;
                    },
                    get length() {
                        return classes().length;
                    },
                    get value() {
                        return el.getAttribute("class") || "";
                    },
                    toString() {
                        return el.getAttribute("class") || "";
                    },
                    forEach(callback, thisArg) {
                        classes().forEach(callback, thisArg);
                    },
                    // DOMTokenList is iterable: `[...el.classList]`, `for...of`
                    [Symbol.iterator]() {
                        return classes()[Symbol.iterator]();
                    },
                    entries() {
                        return classes().entries();
                    },
                    keys() {
                        return classes().keys();
                    },
                    values() {
                        return classes().values();
                    },
                    supports() {
                        return true;
                    },
                };
            },
        });

        // `dataset` (DOMStringMap), backed by `data-*` attributes
        Object.defineProperty(elementProto, "dataset", {
            configurable: true,
            get() {
                const el = this;
                const toAttr = (prop) =>
                    "data-" + prop.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
                return new Proxy(Object.create(null), {
                    get(_, prop) {
                        if (typeof prop !== "string") return undefined;
                        const value = el.getAttribute(toAttr(prop));
                        return value === null ? undefined : value;
                    },
                    set(_, prop, value) {
                        if (typeof prop === "string") el.setAttribute(toAttr(prop), String(value));
                        return true;
                    },
                    has(_, prop) {
                        return typeof prop === "string" && el.getAttribute(toAttr(prop)) !== null;
                    },
                    deleteProperty(_, prop) {
                        if (typeof prop === "string") el.removeAttribute(toAttr(prop));
                        return true;
                    },
                });
            },
        });
    }
