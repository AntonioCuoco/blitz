    // Event constructors. `Event` objects are native (their flags are read back
    // by Rust after dispatch), so the constructor delegates to
    // `__blitz_create_event` and adopts the prototype of the class being
    // constructed, which makes `class MyEvent extends Event` work. Events
    // created by Blitz for user input share the same prototype, so they are
    // `instanceof Event` too.
    {
        const eventProto = Object.getPrototypeOf(__blitz_create_event("", false, false, false));
        const Event = function Event(type, init) {
            if (new.target === undefined) {
                throw new TypeError("Failed to construct 'Event': Please use the 'new' operator.");
            }
            if (arguments.length === 0) {
                throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
            }
            const options = init == null ? {} : Object(init);
            const event = __blitz_create_event(
                String(type),
                Boolean(options.bubbles),
                Boolean(options.cancelable),
                Boolean(options.composed),
            );
            if (new.target.prototype !== eventProto) {
                Object.setPrototypeOf(event, new.target.prototype);
            }
            return event;
        };
        Event.prototype = eventProto;
        Object.defineProperty(eventProto, "constructor", {
            value: Event,
            writable: true,
            configurable: true,
        });
        const phases = { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 };
        for (const [name, value] of Object.entries(phases)) {
            Object.defineProperty(Event, name, { value });
            Object.defineProperty(eventProto, name, { value });
        }
        // Legacy initialisation, for events made with `document.createEvent`
        eventProto.initEvent = function initEvent(type, bubbles, cancelable) {
            this.type = String(type);
            this.bubbles = Boolean(bubbles);
            this.cancelable = Boolean(cancelable);
        };
        eventProto.composedPath = function composedPath() {
            const path = [];
            for (let node = this.target; node; node = node.parentNode) path.push(node);
            if (path.length && path[path.length - 1] === document) path.push(globalThis);
            return path;
        };
        Object.defineProperty(eventProto, "cancelBubble", {
            configurable: true,
            get() {
                return false;
            },
            set(value) {
                if (value) this.stopPropagation();
            },
        });
        Object.defineProperty(eventProto, "returnValue", {
            configurable: true,
            get() {
                return !this.defaultPrevented;
            },
            set(value) {
                if (!value) this.preventDefault();
            },
        });
        globalThis.Event = Event;

        // Subclasses: each copies the fields of its init dictionary (with
        // these defaults) onto the event
        const defineEventClass = (name, Parent, fields) => {
            const EventClass = class extends Parent {
                constructor(type, init) {
                    super(type, init);
                    const options = init == null ? {} : Object(init);
                    for (const [field, fallback] of Object.entries(fields)) {
                        Object.defineProperty(this, field, {
                            value: field in options ? options[field] : fallback,
                            writable: true,
                            configurable: true,
                        });
                    }
                }
            };
            Object.defineProperty(EventClass, "name", { value: name });
            globalThis[name] = EventClass;
            return EventClass;
        };
        const modifiers = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
        const CustomEvent = defineEventClass("CustomEvent", Event, { detail: null });
        CustomEvent.prototype.initCustomEvent = function initCustomEvent(type, bubbles, cancelable, detail) {
            this.initEvent(type, bubbles, cancelable);
            this.detail = detail === undefined ? null : detail;
        };
        const UIEvent = defineEventClass("UIEvent", Event, { view: null, detail: 0 });
        defineEventClass("FocusEvent", UIEvent, { relatedTarget: null });
        const MouseEvent = defineEventClass("MouseEvent", UIEvent, {
            screenX: 0, screenY: 0, clientX: 0, clientY: 0, button: 0, buttons: 0,
            relatedTarget: null, ...modifiers,
        });
        defineEventClass("PointerEvent", MouseEvent, {
            pointerId: 0, width: 1, height: 1, pressure: 0, tiltX: 0, tiltY: 0,
            pointerType: "", isPrimary: false,
        });
        defineEventClass("WheelEvent", MouseEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
        defineEventClass("KeyboardEvent", UIEvent, {
            key: "", code: "", location: 0, repeat: false, isComposing: false, ...modifiers,
        });
        defineEventClass("InputEvent", UIEvent, { data: null, inputType: "", isComposing: false });
        defineEventClass("ErrorEvent", Event, {
            message: "", filename: "", lineno: 0, colno: 0, error: undefined,
        });
        // `promise` is a required member of its init dictionary
        const PromiseRejectionEvent = class extends Event {
            constructor(type, init) {
                if (arguments.length < 2) {
                    throw new TypeError(`Failed to construct 'PromiseRejectionEvent': 2 arguments required, but only ${arguments.length} present.`);
                }
                const options = init == null ? {} : Object(init);
                const promise = options.promise;
                if (promise === undefined) {
                    throw new TypeError("Failed to construct 'PromiseRejectionEvent': Failed to read the 'promise' property from 'PromiseRejectionEventInit': Required member is undefined.");
                }
                super(type, init);
                Object.defineProperty(this, "promise", { value: Object(promise), writable: true, configurable: true });
                Object.defineProperty(this, "reason", { value: options.reason, writable: true, configurable: true });
            }
        };
        Object.defineProperty(PromiseRejectionEvent, "name", { value: "PromiseRejectionEvent" });
        globalThis.PromiseRejectionEvent = PromiseRejectionEvent;
        defineEventClass("PopStateEvent", Event, { state: null });
        defineEventClass("HashChangeEvent", Event, { oldURL: "", newURL: "" });
        defineEventClass("SubmitEvent", Event, { submitter: null });
        defineEventClass("MessageEvent", Event, {
            data: null, origin: "", lastEventId: "", source: null, ports: [],
        });
        defineEventClass("ProgressEvent", Event, { lengthComputable: false, loaded: 0, total: 0 });
        defineEventClass("CloseEvent", Event, { wasClean: false, code: 0, reason: "" });

        // `document.createEvent(interface)` (legacy)
        const createEventInterfaces = {
            event: "Event", events: "Event", htmlevents: "Event", customevent: "CustomEvent",
            uievent: "UIEvent", uievents: "UIEvent", focusevent: "FocusEvent",
            mouseevent: "MouseEvent", mouseevents: "MouseEvent", keyboardevent: "KeyboardEvent",
            errorevent: "ErrorEvent", messageevent: "MessageEvent",
        };
        Object.getPrototypeOf(document).createEvent = function createEvent(name) {
            const iface = createEventInterfaces[String(name).toLowerCase()];
            if (!iface) {
                throw new DOMException(
                    `The provided event type ("${name}") is invalid.`,
                    "NotSupportedError",
                );
            }
            return new globalThis[iface]("");
        };

        // `EventTarget`, for script objects (`class Emitter extends EventTarget`).
        // DOM nodes and the window have native implementations of these methods.
        const targetListeners = new WeakMap();
        const listenersOf = (target, type) => {
            let byType = targetListeners.get(target);
            if (!byType) targetListeners.set(target, (byType = new Map()));
            let list = byType.get(type);
            if (!list) byType.set(type, (list = []));
            return list;
        };
        const captureOf = (options) =>
            typeof options === "boolean" ? options : Boolean(options && options.capture);
        class EventTarget {
            addEventListener(type, callback, options) {
                if (callback == null) return;
                const list = listenersOf(this, String(type));
                const capture = captureOf(options);
                if (list.some((l) => l.callback === callback && l.capture === capture)) return;
                const listener = {
                    callback,
                    capture,
                    once: Boolean(options && typeof options === "object" && options.once),
                };
                list.push(listener);
                const signal = options && typeof options === "object" ? options.signal : null;
                if (signal) {
                    signal.addEventListener("abort", () =>
                        this.removeEventListener(type, callback, options));
                }
            }
            removeEventListener(type, callback, options) {
                const list = listenersOf(this, String(type));
                const capture = captureOf(options);
                const index = list.findIndex((l) => l.callback === callback && l.capture === capture);
                if (index !== -1) list.splice(index, 1);
            }
            dispatchEvent(event) {
                if (!(event instanceof Event)) {
                    throw new TypeError("Failed to execute 'dispatchEvent': parameter 1 is not of type 'Event'.");
                }
                event.target = this;
                event.srcElement = this;
                event.currentTarget = this;
                event.eventPhase = 2;
                // Track `stopImmediatePropagation` for this dispatch
                let stopped = false;
                const stop = event.stopImmediatePropagation;
                event.stopImmediatePropagation = function () {
                    stopped = true;
                    return stop.call(this);
                };
                const list = listenersOf(this, event.type);
                const handler = this["on" + event.type];
                const callbacks = list.slice();
                for (const listener of callbacks) {
                    if (listener.once) {
                        const index = list.indexOf(listener);
                        if (index !== -1) list.splice(index, 1);
                    }
                    const { callback } = listener;
                    try {
                        if (typeof callback === "function") callback.call(this, event);
                        else if (callback && typeof callback.handleEvent === "function") callback.handleEvent(event);
                    } catch (error) {
                        queueMicrotask(() => { throw error; });
                    }
                    if (stopped) break;
                }
                if (!stopped && typeof handler === "function") {
                    try {
                        handler.call(this, event);
                    } catch (error) {
                        queueMicrotask(() => { throw error; });
                    }
                }
                delete event.stopImmediatePropagation;
                event.currentTarget = null;
                event.eventPhase = 0;
                return !event.defaultPrevented;
            }
        }
        globalThis.EventTarget = EventTarget;
        // DOM nodes are EventTargets (their own methods take precedence)
        const nodeProto = Object.getPrototypeOf(Object.getPrototypeOf(document));
        Object.setPrototypeOf(nodeProto, EventTarget.prototype);
    }
