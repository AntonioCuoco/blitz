    // Custom elements (`customElements.define`, `class X extends HTMLElement`)
    // and an approximation of shadow DOM.
    //
    // Elements are upgraded by giving their wrapper the class's prototype and
    // running the constructor, whose `super()` call (`HTMLElement`) returns
    // the element being upgraded. Elements are upgraded when created with
    // `document.createElement`, when their name is defined, and when they are
    // inserted (parser, `innerHTML`). Lifecycle callbacks run from an internal
    // `MutationObserver`, so they are delivered as microtasks rather than
    // synchronously. Customized built-ins (`is=`) are not supported.
    //
    // A shadow root is a real element (`<blitz-shadow-root>`, `display:
    // contents`) inserted as the host's first child: its content renders, but
    // it is not encapsulated (selectors and styles cross it, `:host` is
    // rewritten to the host's name) and slotted children render after it
    // instead of in their `<slot>`.
    if (document.documentElement) {
        const documentProto = Object.getPrototypeOf(document);
        const elementProto = Object.getPrototypeOf(document.documentElement);
        const nativeCreateElement = documentProto.createElement;
        const createNative = (name) => nativeCreateElement.call(document, name);
        const Observer = globalThis.MutationObserver;
        const report = (error) => queueMicrotask(() => {
            throw error;
        });

        const definitions = new Map(); // name -> definition
        const byConstructor = new Map(); // constructor -> definition
        const whenDefinedPromises = new Map(); // name -> { promise, resolve }
        const custom = new WeakSet(); // upgraded elements
        const failed = new WeakSet(); // elements whose constructor threw
        const connected = new WeakSet(); // custom elements told they are connected
        // The observed attributes' values last reported to each element
        // (mutation records carry no `oldValue`)
        const attributeValues = new WeakMap();
        const attributeChanged = (element, name) => {
            if (!attributeValues.has(element)) attributeValues.set(element, new Map());
            const values = attributeValues.get(element);
            const oldValue = values.has(name) ? values.get(name) : null;
            const value = element.getAttribute(name);
            values.set(name, value);
            call(element, "attributeChangedCallback", name, oldValue, value);
        };
        let upgrading = null; // the element `HTMLElement()` returns during an upgrade
        // A script stopped by the user does not run the `finally` of `upgrade`:
        // without this the next `new X()` would return the element it was upgrading.
        globalThis.__blitz_script_interrupted = () => { upgrading = null; };

        const reservedNames = new Set([
            "annotation-xml", "color-profile", "font-face", "font-face-src",
            "font-face-uri", "font-face-format", "font-face-name", "missing-glyph",
        ]);
        const validName = (name) =>
            /^[a-z][-.0-9_a-z·À-￿]*-[-.0-9_a-z·À-￿]*$/.test(name) && !reservedNames.has(name);

        const call = (element, method, ...args) => {
            const callback = element[method];
            if (typeof callback !== "function") return;
            try {
                callback.apply(element, args);
            } catch (error) {
                report(error);
            }
        };

        const upgrade = (element, definition) => {
            if (custom.has(element) || failed.has(element)) return;
            const previous = upgrading;
            upgrading = element;
            try {
                const result = new definition.constructor();
                if (result !== element) {
                    throw new TypeError(`Failed to upgrade <${definition.name}>: the constructor did not return the element`);
                }
            } catch (error) {
                failed.add(element);
                report(error);
                return;
            } finally {
                upgrading = previous;
            }
            custom.add(element);
            for (const name of definition.observedAttributes) {
                if (element.getAttribute(name) !== null) attributeChanged(element, name);
            }
            if (element.isConnected) {
                connected.add(element);
                call(element, "connectedCallback");
            }
        };
        const definitionOf = (element) =>
            element && element.nodeType === 1 ? definitions.get(element.localName) : undefined;
        // `node` and its element descendants, in tree order
        const withDescendants = (node) => {
            if (!node || node.nodeType !== 1) return [];
            return [node, ...node.querySelectorAll("*")];
        };

        // Lifecycle, from DOM mutations
        let observer = null;
        const observe = () => {
            if (observer || typeof Observer !== "function") return;
            observer = new Observer((records) => {
                for (const record of records) {
                    if (record.type === "attributes") {
                        const target = record.target;
                        const definition = definitionOf(target);
                        if (definition && custom.has(target) && definition.observedAttributes.includes(record.attributeName)) {
                            attributeChanged(target, record.attributeName);
                        }
                        continue;
                    }
                    for (const node of record.removedNodes) {
                        for (const element of withDescendants(node)) {
                            if (connected.has(element) && !element.isConnected) {
                                connected.delete(element);
                                call(element, "disconnectedCallback");
                            }
                        }
                    }
                    for (const node of record.addedNodes) {
                        for (const element of withDescendants(node)) {
                            if (element.localName === "style") {
                                const host = shadowHostOf(element);
                                if (host) scopeStyle(element, host);
                            }
                            const definition = definitionOf(element);
                            if (!definition) continue;
                            if (!custom.has(element)) {
                                upgrade(element, definition);
                            } else if (element.isConnected && !connected.has(element)) {
                                connected.add(element);
                                call(element, "connectedCallback");
                            }
                        }
                    }
                }
            });
            observer.observe(document, { childList: true, subtree: true, attributes: true });
        };

        // `HTMLElement`: the base class of custom elements
        const HTMLElement = function HTMLElement() {
            const definition = new.target && byConstructor.get(new.target);
            if (!definition) {
                const what = new.target ? `'${new.target.name || "anonymous class"}' is not a defined custom element` : "use new";
                throw new TypeError(`Failed to construct 'HTMLElement': Illegal constructor (${what})`);
            }
            // Constructed directly (`new X()`) rather than upgraded
            const direct = upgrading === null;
            const element = direct ? createNative(definition.name) : upgrading;
            upgrading = null;
            Object.setPrototypeOf(element, new.target.prototype);
            if (direct) custom.add(element);
            return element;
        };
        HTMLElement.prototype = elementProto;
        globalThis.HTMLElement = HTMLElement;

        documentProto.createElement = function createElement(name, options) {
            const element = nativeCreateElement.call(this, name, options);
            const definition = definitionOf(element);
            if (definition) upgrade(element, definition);
            return element;
        };

        class CustomElementRegistry {
            define(name, constructor, options = undefined) {
                name = String(name);
                if (typeof constructor !== "function") {
                    throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': The provided value is not of type 'CustomElementConstructor'.");
                }
                if (!validName(name)) {
                    throw new DOMException(`Failed to execute 'define' on 'CustomElementRegistry': "${name}" is not a valid custom element name`, "SyntaxError");
                }
                if (definitions.has(name)) {
                    throw new DOMException(`Failed to execute 'define' on 'CustomElementRegistry': the name "${name}" has already been used with this registry`, "NotSupportedError");
                }
                if (byConstructor.has(constructor)) {
                    throw new DOMException("Failed to execute 'define' on 'CustomElementRegistry': this constructor has already been used with this registry", "NotSupportedError");
                }
                if (options && options.extends !== undefined) {
                    throw new DOMException("Customized built-in elements are not supported", "NotSupportedError");
                }
                const observed = constructor.observedAttributes;
                const definition = {
                    name,
                    constructor,
                    observedAttributes: observed == null ? [] : Array.from(observed, String),
                };
                definitions.set(name, definition);
                byConstructor.set(constructor, definition);
                observe();
                // By local name, not by a selector made from the name: valid
                // names such as "ce-1.5" are not valid selectors
                for (const element of document.querySelectorAll("*")) {
                    if (element.localName === name) upgrade(element, definition);
                }
                const waiting = whenDefinedPromises.get(name);
                if (waiting) waiting.resolve(constructor);
            }
            get(name) {
                return definitions.get(String(name))?.constructor;
            }
            getName(constructor) {
                return byConstructor.get(constructor)?.name ?? null;
            }
            whenDefined(name) {
                name = String(name);
                if (!validName(name)) {
                    return Promise.reject(new DOMException(`"${name}" is not a valid custom element name`, "SyntaxError"));
                }
                if (definitions.has(name)) return Promise.resolve(definitions.get(name).constructor);
                if (!whenDefinedPromises.has(name)) {
                    let resolve;
                    const promise = new Promise((r) => {
                        resolve = r;
                    });
                    whenDefinedPromises.set(name, { promise, resolve });
                }
                return whenDefinedPromises.get(name).promise;
            }
            upgrade(root) {
                for (const element of withDescendants(root)) {
                    const definition = definitionOf(element);
                    if (definition) upgrade(element, definition);
                }
            }
        }
        globalThis.CustomElementRegistry = CustomElementRegistry;
        globalThis.customElements = new CustomElementRegistry();

        // Shadow roots
        const shadowRoots = new WeakMap(); // host -> { root, mode }
        const shadowHosts = new WeakMap(); // root -> host
        const scopedStyles = new WeakSet();
        // The host of the shadow root containing `node`, if any
        const shadowHostOf = (node) => {
            for (let parent = node.parentNode; parent; parent = parent.parentNode) {
                if (shadowHosts.has(parent)) return shadowHosts.get(parent);
            }
            return null;
        };
        // Make the selectors of a `<style>` in a shadow root match its host
        const scopeStyle = (style, host) => {
            if (scopedStyles.has(style)) return;
            scopedStyles.add(style);
            const name = host.localName;
            const text = style.textContent;
            const scoped = text
                .replace(/:host-context\(([^()]*)\)/g, `$1 ${name}`)
                .replace(/:host\(([^()]*)\)/g, `${name}$1`)
                .replace(/:host\b/g, name)
                .replace(/::slotted\(([^()]*)\)/g, `${name} $1`);
            if (scoped !== text) style.textContent = scoped;
        };
        const ShadowRoot = function ShadowRoot() {
            throw new TypeError("Illegal constructor");
        };
        ShadowRoot.prototype = Object.create(elementProto, {
            constructor: { value: ShadowRoot, writable: true, configurable: true },
            host: { get() { return shadowHosts.get(this) ?? null; }, configurable: true },
            mode: { get() { return shadowRoots.get(shadowHosts.get(this))?.mode ?? "open"; }, configurable: true },
            delegatesFocus: { get() { return shadowRoots.get(shadowHosts.get(this))?.delegatesFocus ?? false; }, configurable: true },
            slotAssignment: { get() { return "named"; }, configurable: true },
            activeElement: { get() { return document.activeElement; }, configurable: true },
        });
        globalThis.ShadowRoot = ShadowRoot;

        const shadowCapable = new Set([
            "article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3",
            "h4", "h5", "h6", "header", "main", "nav", "p", "section", "span",
        ]);
        Object.defineProperty(elementProto, "attachShadow", {
            configurable: true,
            writable: true,
            value: function attachShadow(init) {
                compatUse("element.attachShadow");
                const mode = init?.mode;
                if (mode !== "open" && mode !== "closed") {
                    throw new TypeError("Failed to execute 'attachShadow' on 'Element': The provided value is not a valid enum value of type ShadowRootMode.");
                }
                if (!shadowCapable.has(this.localName) && !this.localName.includes("-")) {
                    throw new DOMException(`Failed to execute 'attachShadow' on 'Element': This element does not support attachShadow`, "NotSupportedError");
                }
                if (shadowRoots.has(this)) {
                    throw new DOMException("Failed to execute 'attachShadow' on 'Element': Shadow root cannot be created on a host which already hosts a shadow tree.", "NotSupportedError");
                }
                const root = createNative("blitz-shadow-root");
                root.setAttribute("style", "display: contents");
                Object.setPrototypeOf(root, ShadowRoot.prototype);
                shadowRoots.set(this, { root, mode, delegatesFocus: Boolean(init.delegatesFocus) });
                shadowHosts.set(root, this);
                observe();
                this.insertBefore(root, this.firstChild);
                return root;
            },
        });
        Object.defineProperty(elementProto, "shadowRoot", {
            configurable: true,
            get() {
                const shadow = shadowRoots.get(this);
                return shadow && shadow.mode === "open" ? shadow.root : null;
            },
        });

        // `<slot>`: the host's children assigned to it
        const assigned = (slot, flatten) => {
            const host = shadowHostOf(slot);
            if (!host) return flatten ? Array.from(slot.childNodes) : [];
            const name = slot.getAttribute("name") ?? "";
            const nodes = Array.from(host.childNodes).filter((node) => {
                if (shadowHosts.has(node)) return false;
                if (node.nodeType === 1) return (node.getAttribute("slot") ?? "") === name;
                return name === "" && node.nodeType === 3;
            });
            return nodes.length || !flatten ? nodes : Array.from(slot.childNodes);
        };
        Object.defineProperty(elementProto, "assignedNodes", {
            configurable: true,
            writable: true,
            value: function assignedNodes(options) {
                return assigned(this, Boolean(options?.flatten));
            },
        });
        Object.defineProperty(elementProto, "assignedElements", {
            configurable: true,
            writable: true,
            value: function assignedElements(options) {
                return assigned(this, Boolean(options?.flatten)).filter((node) => node.nodeType === 1);
            },
        });
        Object.defineProperty(elementProto, "assignedSlot", {
            configurable: true,
            get() {
                // The shadow root sits among the host's children here, but it
                // is not slottable: assigned to a slot of its own tree it made
                // a cycle for code walking up through slots (the
                // IntersectionObserver polyfill on reddit.com spun forever).
                if (shadowHosts.has(this)) return null;
                const host = this.parentNode;
                const shadow = host && shadowRoots.get(host);
                if (!shadow || shadow.mode !== "open") return null;
                const name = this.nodeType === 1 ? this.getAttribute("slot") ?? "" : "";
                return Array.from(shadow.root.querySelectorAll("slot"))
                    .find((slot) => (slot.getAttribute("name") ?? "") === name) ?? null;
            },
        });

        // `attachInternals()`: form association and custom states are not
        // implemented, the object only keeps what it is given
        Object.defineProperty(elementProto, "attachInternals", {
            configurable: true,
            writable: true,
            value: function attachInternals() {
                const element = this;
                return {
                    shadowRoot: shadowRoots.get(element)?.root ?? null,
                    form: null,
                    labels: [],
                    states: new Set(),
                    validity: { valid: true },
                    validationMessage: "",
                    willValidate: false,
                    setFormValue() {},
                    setValidity() {},
                    checkValidity: () => true,
                    reportValidity: () => true,
                };
            },
        });
    }
