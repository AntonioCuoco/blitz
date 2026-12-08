    // `performance`: high resolution time on the document clock, plus user
    // timing marks and measures. `PerformanceObserver` exists for feature
    // detection but never reports entries.
    if (typeof globalThis.performance === "undefined") {
        const timeOrigin = __blitz_time_origin();
        const entries = [];
        const makeEntry = (name, entryType, startTime, duration, detail) => ({
            name,
            entryType,
            startTime,
            duration,
            detail: detail === undefined ? null : detail,
            toJSON() {
                return { name, entryType, startTime, duration };
            },
        });
        const markTime = (mark) => {
            if (typeof mark === "number") return mark;
            const found = entries.filter((e) => e.entryType === "mark" && e.name === String(mark)).pop();
            if (!found) {
                throw new DOMException(`The mark '${mark}' does not exist.`, "SyntaxError");
            }
            return found.startTime;
        };
        const clearEntries = (entryType, name) => {
            for (let i = entries.length - 1; i >= 0; i--) {
                if (entries[i].entryType === entryType && (name === undefined || entries[i].name === String(name))) {
                    entries.splice(i, 1);
                }
            }
        };
        const performance = {
            timeOrigin,
            now() {
                return __blitz_performance_now();
            },
            mark(name, options) {
                const startTime = options && options.startTime !== undefined
                    ? Number(options.startTime)
                    : __blitz_performance_now();
                const entry = makeEntry(String(name), "mark", startTime, 0, options && options.detail);
                entries.push(entry);
                return entry;
            },
            measure(name, startOrOptions, endMark) {
                let start = 0;
                let end = __blitz_performance_now();
                let detail;
                if (startOrOptions && typeof startOrOptions === "object") {
                    if (startOrOptions.start !== undefined) start = markTime(startOrOptions.start);
                    if (startOrOptions.end !== undefined) end = markTime(startOrOptions.end);
                    if (startOrOptions.duration !== undefined) end = start + Number(startOrOptions.duration);
                    detail = startOrOptions.detail;
                } else if (startOrOptions !== undefined) {
                    start = markTime(startOrOptions);
                }
                if (endMark !== undefined) end = markTime(endMark);
                const entry = makeEntry(String(name), "measure", start, end - start, detail);
                entries.push(entry);
                return entry;
            },
            getEntries() {
                return entries.slice();
            },
            getEntriesByType(type) {
                return entries.filter((e) => e.entryType === String(type));
            },
            getEntriesByName(name, type) {
                return entries.filter((e) => e.name === String(name) && (type === undefined || e.entryType === String(type)));
            },
            clearMarks(name) {
                clearEntries("mark", name);
            },
            clearMeasures(name) {
                clearEntries("measure", name);
            },
            clearResourceTimings() {},
            setResourceTimingBufferSize() {},
            // Legacy Navigation Timing: only the start is known
            timing: { navigationStart: Math.round(timeOrigin) },
            navigation: { type: 0, redirectCount: 0 },
            toJSON() {
                return { timeOrigin };
            },
        };
        globalThis.performance = performance;
    }
    if (typeof globalThis.PerformanceObserver === "undefined") {
        globalThis.PerformanceObserver = class PerformanceObserver {
            constructor(callback) {
                if (typeof callback !== "function") {
                    throw new TypeError("Failed to construct 'PerformanceObserver': parameter 1 is not a function.");
                }
            }
            observe() {}
            disconnect() {}
            takeRecords() {
                return [];
            }
            static get supportedEntryTypes() {
                return [];
            }
        };
    }

    // `requestIdleCallback`: runs the callback on a short timer, with a 50ms
    // idle budget
    if (typeof globalThis.requestIdleCallback === "undefined") {
        globalThis.requestIdleCallback = function requestIdleCallback(callback) {
            return setTimeout(() => {
                const deadline = performance.now() + 50;
                callback({
                    didTimeout: false,
                    timeRemaining: () => Math.max(0, deadline - performance.now()),
                });
            }, 1);
        };
        globalThis.cancelIdleCallback = function cancelIdleCallback(id) {
            clearTimeout(id);
        };
    }

    // `localStorage` / `sessionStorage`: in-memory `Storage` objects (nothing
    // is persisted when the document goes away). Items are also exposed as
    // properties (`localStorage.theme`), as in browsers.
    if (typeof globalThis.localStorage === "undefined") {
        const storageData = new WeakMap();
        const dataOf = (storage) => {
            const data = storageData.get(storage);
            if (!data) throw new TypeError("Illegal invocation");
            return data;
        };
        class Storage {
            constructor() {
                throw new TypeError("Illegal constructor");
            }
            get length() {
                return dataOf(this).size;
            }
            key(index) {
                const key = [...dataOf(this).keys()][Number(index) >>> 0];
                return key === undefined ? null : key;
            }
            getItem(key) {
                const data = dataOf(this);
                key = String(key);
                return data.has(key) ? data.get(key) : null;
            }
            setItem(key, value) {
                dataOf(this).set(String(key), String(value));
            }
            removeItem(key) {
                dataOf(this).delete(String(key));
            }
            clear() {
                dataOf(this).clear();
            }
        }
        const isOwnItem = (target, prop) =>
            typeof prop === "string" && !(prop in Storage.prototype) && dataOf(target).has(prop);
        const makeStorage = () => {
            const target = Object.create(Storage.prototype);
            const data = new Map();
            storageData.set(target, data);
            const proxy = new Proxy(target, {
                get(target, prop, receiver) {
                    if (isOwnItem(target, prop)) return data.get(prop);
                    return Reflect.get(target, prop, receiver);
                },
                set(target, prop, value) {
                    if (typeof prop !== "string" || prop in Storage.prototype) {
                        return Reflect.set(target, prop, value);
                    }
                    data.set(prop, String(value));
                    return true;
                },
                has(target, prop) {
                    return isOwnItem(target, prop) || Reflect.has(target, prop);
                },
                deleteProperty(target, prop) {
                    if (typeof prop === "string") data.delete(prop);
                    return true;
                },
                ownKeys() {
                    return [...data.keys()];
                },
                getOwnPropertyDescriptor(target, prop) {
                    if (!isOwnItem(target, prop)) return undefined;
                    return { value: data.get(prop), writable: true, enumerable: true, configurable: true };
                },
            });
            storageData.set(proxy, data);
            return proxy;
        };
        globalThis.Storage = Storage;
        globalThis.localStorage = makeStorage();
        globalThis.sessionStorage = makeStorage();
    }

    // `MutationObserver`. Rust buffers the document's mutations and passes
    // them to `__blitz_deliver_mutations` after each microtask checkpoint, as
    // `[seq, type, target, node, attributeName, previousSibling, removed]`
    // arrays. Records have no `oldValue`.
    {
        const observers = new Set();
        // Whether `node` is `ancestor` or inside it. Nodes removed in the batch
        // being delivered still count as inside their former parent, so that
        // changes made to a node just before its removal are reported to
        // subtree observers of its old ancestors (the spec's "transient
        // registered observers").
        const isWithin = (ancestor, node, formerParents) => {
            const seen = new Set();
            for (let n = node; n && !seen.has(n); n = n.parentNode ?? formerParents.get(n)) {
                if (n === ancestor) return true;
                seen.add(n);
            }
            return false;
        };
        const nodeList = (nodes) => {
            const list = nodes.slice();
            list.item = (index) => list[index] ?? null;
            return list;
        };
        class MutationObserver {
            #callback;
            #registrations = [];
            #queue = [];
            constructor(callback) {
                if (typeof callback !== "function") {
                    throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'MutationCallback'.");
                }
                this.#callback = callback;
            }
            observe(target, options = {}) {
                if (!target || typeof target.nodeType !== "number") {
                    throw new TypeError("Failed to execute 'observe' on 'MutationObserver': parameter 1 is not of type 'Node'.");
                }
                options = { ...options };
                if ((options.attributeOldValue || options.attributeFilter) && options.attributes === undefined) {
                    options.attributes = true;
                }
                if (options.characterDataOldValue && options.characterData === undefined) {
                    options.characterData = true;
                }
                if (!options.childList && !options.attributes && !options.characterData) {
                    throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
                }
                const since = __blitz_observe_mutations();
                const existing = this.#registrations.find((r) => r.target === target);
                if (existing) {
                    existing.options = options;
                } else {
                    this.#registrations.push({ target, options, since });
                }
                observers.add(this);
            }
            disconnect() {
                this.#registrations = [];
                this.#queue = [];
                observers.delete(this);
            }
            takeRecords() {
                const records = this.#queue;
                this.#queue = [];
                return records;
            }
            // Queue the records this observer is interested in. Returns true if any.
            static enqueue(observer, raw, formerParents) {
                return observer.#enqueue(raw, formerParents);
            }
            static notify(observer) {
                observer.#notify();
            }
            #enqueue(raw, formerParents) {
                const [seq, type, target, node, attributeName, previousSibling, removed] = raw;
                const interested = this.#registrations.some(({ target: observed, options, since }) => {
                    if (seq < since) return false;
                    if (observed !== target && !(options.subtree && isWithin(observed, target, formerParents))) return false;
                    if (type === "childList") return Boolean(options.childList);
                    if (type === "characterData") return Boolean(options.characterData);
                    if (!options.attributes) return false;
                    return !options.attributeFilter || [...options.attributeFilter].includes(attributeName);
                });
                if (!interested) return false;
                this.#queue.push({
                    type,
                    target,
                    addedNodes: nodeList(type === "childList" && !removed ? [node] : []),
                    removedNodes: nodeList(type === "childList" && removed ? [node] : []),
                    previousSibling: previousSibling,
                    nextSibling: type === "childList" && !removed ? node.nextSibling : null,
                    attributeName: type === "attributes" ? attributeName : null,
                    attributeNamespace: null,
                    oldValue: null,
                });
                return true;
            }
            #notify() {
                const records = this.takeRecords();
                if (records.length === 0) return;
                try {
                    this.#callback.call(this, records, this);
                } catch (error) {
                    queueMicrotask(() => {
                        throw error;
                    });
                }
            }
        }
        const { enqueue, notify } = MutationObserver;
        delete MutationObserver.enqueue;
        delete MutationObserver.notify;
        globalThis.MutationObserver = MutationObserver;
        globalThis.WebKitMutationObserver = MutationObserver;
        globalThis.__blitz_deliver_mutations = function (records) {
            const notified = new Set();
            const formerParents = new Map();
            for (const [, type, target, node, , , removed] of records) {
                if (type === "childList" && removed && !formerParents.has(node)) {
                    formerParents.set(node, target);
                }
            }
            for (const raw of records) {
                for (const observer of observers) {
                    if (enqueue(observer, raw, formerParents)) notified.add(observer);
                }
            }
            for (const observer of notified) notify(observer);
        };
    }

    // `WebSocket`: networking is not available to scripts yet, so a socket
    // stays in the CONNECTING state and never opens. Pages which only use a
    // socket for optional features (e.g. a dev server's hot reload) keep
    // working; `send()` throws, as it does on a socket that is still connecting.
    if (typeof globalThis.WebSocket === "undefined") {
        class WebSocket extends EventTarget {
            constructor(url, protocols) {
                super();
                const resolved = new URL(String(url), location.href);
                if (resolved.protocol === "http:") resolved.protocol = "ws:";
                if (resolved.protocol === "https:") resolved.protocol = "wss:";
                this.url = resolved.href;
                this.readyState = WebSocket.CONNECTING;
                this.protocol = "";
                this.extensions = "";
                this.bufferedAmount = 0;
                this.binaryType = "blob";
                this.onopen = null;
                this.onmessage = null;
                this.onerror = null;
                this.onclose = null;
            }
            send() {
                if (this.readyState === WebSocket.CONNECTING) {
                    throw new DOMException("Still in CONNECTING state.", "InvalidStateError");
                }
            }
            close(code, reason) {
                if (this.readyState >= WebSocket.CLOSING) return;
                this.readyState = WebSocket.CLOSED;
                setTimeout(() => {
                    this.dispatchEvent(new CloseEvent("close", {
                        wasClean: false,
                        code: code === undefined ? 1006 : Number(code),
                        reason: reason === undefined ? "" : String(reason),
                    }));
                }, 0);
            }
        }
        const states = { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 };
        for (const [name, value] of Object.entries(states)) {
            Object.defineProperty(WebSocket, name, { value });
            Object.defineProperty(WebSocket.prototype, name, { value });
        }
        globalThis.WebSocket = WebSocket;
    }
