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
        // Legacy Navigation Timing (`performance.timing`): absolute times, filled
        // in as the page loads. Their names are also valid marks for `measure`
        // (`performance.measure("x", "navigationStart")`).
        const legacyNames = [
            "navigationStart", "unloadEventStart", "unloadEventEnd", "redirectStart", "redirectEnd",
            "fetchStart", "domainLookupStart", "domainLookupEnd", "connectStart", "connectEnd",
            "secureConnectionStart", "requestStart", "responseStart", "responseEnd", "domLoading",
            "domInteractive", "domContentLoadedEventStart", "domContentLoadedEventEnd", "domComplete",
            "loadEventStart", "loadEventEnd",
        ];
        const timing = {};
        for (const name of legacyNames) timing[name] = 0;
        for (const name of ["navigationStart", "fetchStart", "domainLookupStart", "domainLookupEnd", "connectStart",
            "connectEnd", "requestStart", "responseStart", "responseEnd", "domLoading"]) {
            timing[name] = Math.round(timeOrigin);
        }
        const stamp = (...names) => {
            const now = Math.round(timeOrigin + __blitz_performance_now());
            for (const name of names) timing[name] = now;
        };
        document.addEventListener("DOMContentLoaded", () => stamp("domInteractive", "domContentLoadedEventStart", "domContentLoadedEventEnd"));
        addEventListener("load", () => stamp("domComplete", "loadEventStart", "loadEventEnd"));
        const markTime = (mark) => {
            if (typeof mark === "number") return mark;
            if (legacyNames.includes(String(mark))) {
                const value = timing[String(mark)];
                if (!value) throw new DOMException(`'${mark}' is empty: the event has not happened yet.`, "InvalidAccessError");
                return value - timeOrigin;
            }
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
        // Navigation Timing level 2: the `navigation` entry (relative times).
        const navigationEntry = () => {
            const rel = (name) => (timing[name] ? timing[name] - timeOrigin : 0);
            const entry = makeEntry(location.href, "navigation", 0, rel("loadEventEnd"), undefined);
            Object.assign(entry, {
                type: "navigate", redirectCount: 0, initiatorType: "navigation", nextHopProtocol: "http/1.1",
                fetchStart: 0, domainLookupStart: 0, domainLookupEnd: 0, connectStart: 0, connectEnd: 0,
                requestStart: 0, responseStart: 0, responseEnd: 0, transferSize: 0, encodedBodySize: 0, decodedBodySize: 0,
                domInteractive: rel("domInteractive"), domContentLoadedEventStart: rel("domContentLoadedEventStart"),
                domContentLoadedEventEnd: rel("domContentLoadedEventEnd"), domComplete: rel("domComplete"),
                loadEventStart: rel("loadEventStart"), loadEventEnd: rel("loadEventEnd"),
            });
            return entry;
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
                if (String(type) === "navigation") return [navigationEntry()];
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
            timing,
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
                compatUse("PerformanceObserver");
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
        // The `localStorage` object (target and proxy): its uses are counted
        const persistent = new WeakSet();
        const dataOf = (storage) => {
            const data = storageData.get(storage);
            if (!data) throw new TypeError("Illegal invocation");
            if (persistent.has(storage)) compatUse("localStorage");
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
        const makeStorage = (isLocal) => {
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
                    if (isLocal) compatUse("localStorage");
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
            if (isLocal) {
                persistent.add(target);
                persistent.add(proxy);
            }
            return proxy;
        };
        globalThis.Storage = Storage;
        globalThis.localStorage = makeStorage(true);
        globalThis.sessionStorage = makeStorage(false);
    }

    // `MutationObserver`. Rust buffers the document's mutations and passes
    // them to `__blitz_queue_mutation_records` before the next microtask is
    // queued (see runtime/event_loop.rs), which is when the standard's order
    // can first tell the difference, as
    // `[seq, type, target, node, attributeName, previousSibling, removed]`
    // arrays. Records have no `oldValue`.
    //
    // As in the standard, each node has its list of registered observers
    // (`registrationsOf`, a WeakMap: the node keeps its observers alive) and
    // an observer only holds weak references to the nodes it observes. So an
    // observed node that is removed and dropped is freed with its observers,
    // without `disconnect()`, and delivering a record only looks at the
    // observers of the target and its ancestors, not at every observer.
    {
        const registrationsOf = new WeakMap(); // node -> [{ observer, options, since }]
        // The observers of `target` and of its ancestors (subtree ones only)
        // interested in `raw`, each once. Nodes removed in the batch being
        // delivered still count as inside their former parent, so that changes
        // made to a node just before its removal are reported to subtree
        // observers of its old ancestors (the spec's "transient registered
        // observers").
        // Only nodes with a wrapper can have registrations, so the walk asks
        // Rust for the existing wrappers of the ancestors instead of creating
        // one per ancestor with `parentNode`.
        const interestedObservers = (raw, formerParents) => {
            const [seq, type, target, , attributeName] = raw;
            const interested = new Set();
            const seen = new Set();
            for (let start = target; start && !seen.has(start); ) {
                const chain = __blitz_wrapped_ancestors(start);
                for (const n of chain) {
                    if (seen.has(n)) break;
                    seen.add(n);
                    const registrations = registrationsOf.get(n);
                    if (!registrations) continue;
                    for (const { observer, options, since } of registrations) {
                        if (seq < since || (n !== target && !options.subtree)) continue;
                        if (wantsRecord(options, type, attributeName)) interested.add(observer);
                    }
                }
                // A tree removed in this batch continues at its former parent
                const top = chain[chain.length - 1];
                start = top && !__blitz_has_parent(top) ? formerParents.get(top) : undefined;
            }
            return interested;
        };
        const wantsRecord = (options, type, attributeName) => {
            if (type === "childList") return Boolean(options.childList);
            if (type === "characterData") return Boolean(options.characterData);
            if (!options.attributes) return false;
            return !options.attributeFilter || [...options.attributeFilter].includes(attributeName);
        };
        const nodeList = (nodes) => {
            const list = nodes.slice();
            list.item = (index) => list[index] ?? null;
            return list;
        };
        class MutationObserver {
            #callback;
            // Weak references to the observed nodes (the standard's "node
            // list"), so that `disconnect()` can find its registrations
            #observed = [];
            // How long `#observed` may grow before the dead references are dropped
            #observedPruneAt = 16;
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
                let registrations = registrationsOf.get(target);
                if (!registrations) registrationsOf.set(target, (registrations = []));
                const existing = registrations.find((r) => r.observer === this);
                if (existing) {
                    existing.options = options;
                    return;
                }
                registrations.push({ observer: this, options, since });
                this.#observed.push(new WeakRef(target));
                if (this.#observed.length >= this.#observedPruneAt) {
                    this.#observed = this.#observed.filter((ref) => ref.deref() !== undefined);
                    this.#observedPruneAt = Math.max(16, this.#observed.length * 2);
                }
            }
            disconnect() {
                for (const ref of this.#observed) {
                    const node = ref.deref();
                    const registrations = node && registrationsOf.get(node);
                    if (!registrations) continue;
                    const index = registrations.findIndex((r) => r.observer === this);
                    if (index !== -1) registrations.splice(index, 1);
                    if (registrations.length === 0) registrationsOf.delete(node);
                }
                this.#observed = [];
                this.#queue = [];
            }
            takeRecords() {
                // The records of the mutations made since the last microtask
                // was queued are still in Rust
                __blitz_flush_mutation_records();
                const records = this.#queue;
                this.#queue = [];
                return records;
            }
            static enqueue(observer, raw) {
                observer.#enqueue(raw);
            }
            static notify(observer) {
                observer.#notify();
            }
            #enqueue(raw) {
                const [, type, target, node, attributeName, previousSibling, removed] = raw;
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
        // Observers in the order they first got a record (the standard's
        // "pending mutation observers")
        let pendingObservers = new Set();
        // Removed nodes and their former parents, until the observers are
        // told (the standard's transient registered observers). Bounded, for
        // pages that remove many nodes that no observer looks at.
        let formerParents = new Map();
        const MAX_FORMER_PARENTS = 1000;
        // Queue the records with the observers interested in them, as the
        // standard does at the time of the mutation. Returns whether any
        // observer got one: then the mutation observer microtask is queued.
        globalThis.__blitz_queue_mutation_records = function (records) {
            if (formerParents.size > MAX_FORMER_PARENTS && pendingObservers.size === 0) {
                formerParents = new Map();
            }
            for (const [, type, target, node, , , removed] of records) {
                if (type === "childList" && removed && !formerParents.has(node)) {
                    formerParents.set(node, target);
                }
            }
            let queued = false;
            for (const raw of records) {
                for (const observer of interestedObservers(raw, formerParents)) {
                    enqueue(observer, raw);
                    pendingObservers.add(observer);
                    queued = true;
                }
            }
            return queued;
        };
        // The mutation observer microtask: call the pending observers.
        globalThis.__blitz_notify_mutation_observers = function () {
            const notified = pendingObservers;
            pendingObservers = new Set();
            formerParents = new Map();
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
                compatUse("WebSocket");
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

    // `String(location)` gives the URL, as in browsers
    for (const name of ["toString", "valueOf"]) {
        Object.defineProperty(location, name, {
            value: name === "toString" ? function toString() { return this.href; } : function valueOf() { return this; },
            writable: true,
            configurable: true,
        });
    }

    // The page is focused; it is hidden while its window is minimized
    // (`ScriptDocument::set_page_visible`)
    {
        const documentProto = Object.getPrototypeOf(document);
        const define = (name, get) => {
            if (!(name in documentProto)) {
                Object.defineProperty(documentProto, name, { get, configurable: true });
            }
        };
        define("visibilityState", () => (__blitz_page_hidden() ? "hidden" : "visible"));
        define("hidden", () => __blitz_page_hidden());
        if (!("hasFocus" in documentProto)) {
            documentProto.hasFocus = function hasFocus() {
                return true;
            };
        }
        // What sites read from `navigator`, consistent with the network
        // identity (blitz_traits::identity). Features Blitz does not have
        // (camera, location, clipboard reading...) answer like a browser whose
        // user said no, rather than being missing: feature detection then
        // takes the normal "not allowed" path instead of throwing.
        const info = __blitz_navigator_info();
        const resolved = (value) => Promise.resolve(value);
        const denied = (what) => Promise.reject(new DOMException(what + " is not allowed", "NotAllowedError"));
        const listeners = { addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; } };
        const brands = Object.freeze([
            Object.freeze({ brand: "Chromium", version: info.chromium }),
            Object.freeze({ brand: "Not_A Brand", version: "24" }),
        ]);
        const navigatorFields = {
            platform: info.platform,
            vendor: "Google Inc.",
            vendorSub: "",
            product: "Gecko",
            productSub: "20030107",
            appCodeName: "Mozilla",
            appName: "Netscape",
            appVersion: info.userAgent.replace(/^Mozilla\//, ""),
            onLine: true,
            cookieEnabled: true,
            maxTouchPoints: 0,
            hardwareConcurrency: info.cores,
            deviceMemory: 8,
            webdriver: false,
            pdfViewerEnabled: false,
            doNotTrack: null,
            userAgentData: Object.freeze({
                brands,
                mobile: false,
                platform: info.hintsPlatform,
                getHighEntropyValues(hints) {
                    const all = {
                        brands, mobile: false, platform: info.hintsPlatform,
                        architecture: "x86", bitness: "64", model: "", platformVersion: "10.0.0",
                        uaFullVersion: info.chromium + ".0.0.0",
                        fullVersionList: brands.map((b) => ({ brand: b.brand, version: b.version + ".0.0.0" })),
                        wow64: false,
                    };
                    const out = { brands, mobile: false, platform: info.hintsPlatform };
                    for (const hint of hints || []) if (hint in all) out[hint] = all[hint];
                    return resolved(out);
                },
                toJSON() { return { brands, mobile: false, platform: info.hintsPlatform }; },
            }),
            connection: Object.freeze({ effectiveType: "4g", downlink: 10, rtt: 50, saveData: false, type: "unknown", onchange: null, ...listeners }),
            permissions: Object.freeze({
                query(descriptor) {
                    compatUse("navigator.permissions");
                    const name = descriptor && descriptor.name;
                    if (!name) return Promise.reject(new TypeError("permissions.query: missing name"));
                    return resolved({ name, state: "prompt", onchange: null, ...listeners });
                },
            }),
            clipboard: Object.freeze({
                writeText: () => (compatUse("navigator.clipboard"), resolved(undefined)),
                write: () => (compatUse("navigator.clipboard"), resolved(undefined)),
                readText: () => (compatUse("navigator.clipboard"), denied("Reading the clipboard")),
                read: () => (compatUse("navigator.clipboard"), denied("Reading the clipboard")),
                ...listeners,
            }),
            storage: Object.freeze({
                estimate: () => (compatUse("navigator.storage"), resolved({ quota: 1 << 30, usage: 0 })),
                persist: () => (compatUse("navigator.storage"), resolved(false)),
                persisted: () => (compatUse("navigator.storage"), resolved(false)),
            }),
            mediaDevices: Object.freeze({
                enumerateDevices: () => (compatUse("navigator.mediaDevices"), resolved([])),
                getUserMedia: () => (compatUse("navigator.mediaDevices"), denied("Camera and microphone")),
                getDisplayMedia: () => (compatUse("navigator.mediaDevices"), denied("Screen capture")),
                ondevicechange: null,
                ...listeners,
            }),
            geolocation: Object.freeze({
                getCurrentPosition(_success, error) {
                    compatUse("navigator.geolocation");
                    if (typeof error === "function") setTimeout(() => error({ code: 1, message: "User denied Geolocation", PERMISSION_DENIED: 1 }));
                },
                watchPosition(_success, error) {
                    compatUse("navigator.geolocation");
                    if (typeof error === "function") setTimeout(() => error({ code: 1, message: "User denied Geolocation", PERMISSION_DENIED: 1 }));
                    return 0;
                },
                clearWatch() {},
            }),
            sendBeacon(url, data) {
                // Fire and forget, as browsers do (analytics on page exit).
                try {
                    fetch(url, { method: "POST", body: data === undefined ? null : data, keepalive: true }).catch(() => {});
                    return true;
                } catch (e) {
                    return false;
                }
            },
            javaEnabled: () => false,
            vibrate: () => false,
            registerProtocolHandler() {},
        };
        for (const [name, value] of Object.entries(navigatorFields)) {
            if (!(name in navigator)) navigator[name] = value;
        }
        // The embedder's languages (ScriptDocument::set_languages), read when asked.
        for (const [name, get] of [["languages", () => Object.freeze([...__blitz_navigator_info().languages])], ["language", () => __blitz_navigator_info().languages[0]]]) {
            if (!(name in navigator)) Object.defineProperty(navigator, name, { get, configurable: true, enumerable: true });
        }
    }

    // `AbortController` / `AbortSignal`
    if (typeof globalThis.AbortController === "undefined") {
        const abortError = () => new DOMException("signal is aborted without reason", "AbortError");
        let constructing = false;
        class AbortSignal extends EventTarget {
            #aborted = false;
            #reason = undefined;
            constructor() {
                if (!constructing) throw new TypeError("Illegal constructor");
                super();
                this.onabort = null;
            }
            get aborted() {
                return this.#aborted;
            }
            get reason() {
                return this.#reason;
            }
            throwIfAborted() {
                if (this.#aborted) throw this.#reason;
            }
            static #create() {
                constructing = true;
                try {
                    return new AbortSignal();
                } finally {
                    constructing = false;
                }
            }
            static #signalAbort(signal, reason) {
                if (signal.#aborted) return;
                signal.#aborted = true;
                signal.#reason = reason === undefined ? abortError() : reason;
                signal.dispatchEvent(new Event("abort"));
            }
            static abort(reason) {
                const signal = AbortSignal.#create();
                AbortSignal.#signalAbort(signal, reason);
                return signal;
            }
            static timeout(ms) {
                const signal = AbortSignal.#create();
                setTimeout(() => {
                    AbortSignal.#signalAbort(signal, new DOMException("signal timed out", "TimeoutError"));
                }, Number(ms));
                return signal;
            }
            static any(signals) {
                const result = AbortSignal.#create();
                for (const signal of signals) {
                    if (signal.aborted) {
                        AbortSignal.#signalAbort(result, signal.reason);
                        return result;
                    }
                }
                for (const signal of signals) {
                    signal.addEventListener("abort", () => AbortSignal.#signalAbort(result, signal.reason));
                }
                return result;
            }
            // Internal: used by AbortController
            static __create() {
                return AbortSignal.#create();
            }
            static __abort(signal, reason) {
                AbortSignal.#signalAbort(signal, reason);
            }
        }
        const createSignal = AbortSignal.__create;
        const signalAbort = AbortSignal.__abort;
        delete AbortSignal.__create;
        delete AbortSignal.__abort;
        class AbortController {
            #signal = createSignal();
            get signal() {
                return this.#signal;
            }
            abort(reason) {
                signalAbort(this.#signal, reason);
            }
        }
        globalThis.AbortSignal = AbortSignal;
        globalThis.AbortController = AbortController;

        // `fetch` is synchronous underneath, so only a signal that is already
        // aborted when `fetch` is called can stop it
        const fetchWithoutSignal = globalThis.fetch;
        globalThis.fetch = function fetch(input, init) {
            const signal = (init && init.signal) || (input && typeof input === "object" && input.signal);
            if (signal && signal.aborted) return Promise.reject(signal.reason);
            return fetchWithoutSignal(input, init);
        };
    }

    // `crypto`: secure random numbers. `crypto.subtle` is not available.
    if (typeof globalThis.crypto === "undefined") {
        const integerArrays = [
            Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
            Int32Array, Uint32Array, BigInt64Array, BigUint64Array,
        ];
        const crypto = {
            getRandomValues(array) {
                if (!integerArrays.some((Type) => array instanceof Type)) {
                    throw new DOMException(
                        "The provided ArrayBufferView is not an integer array type.",
                        "TypeMismatchError",
                    );
                }
                if (array.byteLength > 65536) {
                    throw new DOMException(
                        `The ArrayBufferView's byte length (${array.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`,
                        "QuotaExceededError",
                    );
                }
                const bytes = new Uint8Array(array.buffer, array.byteOffset, array.byteLength);
                bytes.set(__blitz_random_bytes(array.byteLength));
                return array;
            },
            randomUUID() {
                const bytes = __blitz_random_bytes(16);
                bytes[6] = (bytes[6] & 0x0f) | 0x40;
                bytes[8] = (bytes[8] & 0x3f) | 0x80;
                const hex = bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
                return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
            },
        };
        globalThis.crypto = crypto;
    }

    // `BroadcastChannel`: there is a single document, so messages only travel
    // between channels of the same name within it
    if (typeof globalThis.BroadcastChannel === "undefined") {
        // Kept until `close()`, as in browsers for a channel that may still
        // receive messages
        const channels = new Set();
        class BroadcastChannel extends EventTarget {
            #name;
            #closed = false;
            constructor(name) {
                if (arguments.length === 0) {
                    throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required, but only 0 present.");
                }
                super();
                compatUse("BroadcastChannel");
                this.#name = String(name);
                this.onmessage = null;
                this.onmessageerror = null;
                channels.add(this);
            }
            get name() {
                return this.#name;
            }
            postMessage(message) {
                if (this.#closed) {
                    throw new DOMException("Channel is closed", "InvalidStateError");
                }
                const data = structuredClone(message);
                const receivers = [...channels].filter((c) => c !== this && c.#name === this.#name);
                setTimeout(() => {
                    for (const receiver of receivers) {
                        if (receiver.#closed) continue;
                        receiver.dispatchEvent(new MessageEvent("message", { data: structuredClone(data), origin: location.origin }));
                    }
                }, 0);
            }
            close() {
                this.#closed = true;
                channels.delete(this);
            }
        }
        globalThis.BroadcastChannel = BroadcastChannel;
    }

    // `matchMedia`: media queries are evaluated by Stylo against the document's
    // viewport. When the viewport changes, Rust calls `__blitz_media_changed`,
    // which fires `change` at the lists whose result changed.
    if (typeof globalThis.matchMedia === "undefined") {
        class MediaQueryListEvent extends Event {
            constructor(type, init) {
                super(type, init);
                const options = init == null ? {} : Object(init);
                Object.defineProperty(this, "media", { value: String(options.media ?? ""), configurable: true });
                Object.defineProperty(this, "matches", { value: Boolean(options.matches), configurable: true });
            }
        }
        // Weak references to every list, to update them when the viewport
        // changes. A list nobody holds and nobody listens to is freed: pages
        // and frameworks call `matchMedia` again and again.
        const lists = new Set();
        // The lists with `change` listeners or an `onchange` handler: kept
        // alive, as in browsers, so that they can still fire `change`
        // (`matchMedia(q).addListener(f)` keeps no reference to the list)
        const listening = new Set();
        const captureOf = (options) =>
            typeof options === "boolean" ? options : Boolean(options && options.capture);
        let constructing = false;
        class MediaQueryList extends EventTarget {
            #query;
            #media;
            #matches;
            #onchange = null;
            // `change` listeners: callback -> the capture flags it was added with.
            // `once` listeners stay counted after they run: in doubt, keep.
            #changeListeners = new Map();
            constructor(query) {
                if (!constructing) throw new TypeError("Illegal constructor");
                super();
                this.#query = query;
                [this.#matches, this.#media] = __blitz_match_media(query);
                lists.add(new WeakRef(this));
            }
            get onchange() {
                return this.#onchange;
            }
            set onchange(handler) {
                this.#onchange = typeof handler === "function" || (typeof handler === "object" && handler !== null) ? handler : null;
                this.#updateListening();
            }
            addEventListener(type, callback, options) {
                super.addEventListener(type, callback, options);
                if (String(type) !== "change" || callback == null) return;
                let captures = this.#changeListeners.get(callback);
                if (!captures) this.#changeListeners.set(callback, (captures = new Set()));
                captures.add(captureOf(options));
                this.#updateListening();
            }
            removeEventListener(type, callback, options) {
                super.removeEventListener(type, callback, options);
                const captures = String(type) === "change" && this.#changeListeners.get(callback);
                if (!captures) return;
                captures.delete(captureOf(options));
                if (captures.size === 0) this.#changeListeners.delete(callback);
                this.#updateListening();
            }
            #updateListening() {
                if (this.#onchange !== null || this.#changeListeners.size > 0) listening.add(this);
                else listening.delete(this);
            }
            get media() {
                return this.#media;
            }
            get matches() {
                return this.#matches;
            }
            // Legacy listener API
            addListener(listener) {
                this.addEventListener("change", listener);
            }
            removeListener(listener) {
                this.removeEventListener("change", listener);
            }
            static update(list) {
                const [matches] = __blitz_match_media(list.#query);
                if (matches === list.#matches) return;
                list.#matches = matches;
                list.dispatchEvent(new MediaQueryListEvent("change", { media: list.#media, matches }));
            }
        }
        const updateList = MediaQueryList.update;
        delete MediaQueryList.update;
        globalThis.MediaQueryList = MediaQueryList;
        globalThis.MediaQueryListEvent = MediaQueryListEvent;
        globalThis.matchMedia = function matchMedia(query) {
            if (arguments.length === 0) {
                throw new TypeError("Failed to execute 'matchMedia' on 'Window': 1 argument required, but only 0 present.");
            }
            constructing = true;
            try {
                return new MediaQueryList(String(query));
            } finally {
                constructing = false;
            }
        };
        globalThis.__blitz_media_changed = function () {
            for (const ref of [...lists]) {
                const list = ref.deref();
                if (list) updateList(list);
                else lists.delete(ref);
            }
        };
    }

    // `IntersectionObserver` and `ResizeObserver`, measured with
    // `getBoundingClientRect`. After the DOM or the viewport changed, the
    // rendering update (`runtime/rendering.rs`) asks for what each observer
    // has to report (`__blitz_gather_resize_observations`,
    // `__blitz_gather_intersection_observations`) and calls each observer's
    // callback as a callback of its own, with a microtask checkpoint after it.
    //
    // As in browsers, an observer holds its targets weakly and each target
    // keeps its observers alive: an observed element that is removed and
    // dropped is freed without `unobserve()`, with the observers only it kept.
    {
        // Weak references to the observers with targets, for the updates
        const layoutObservers = new Set();
        const layoutObserverRefs = new WeakMap(); // observer -> its WeakRef in `layoutObservers`
        const observersOfTarget = new WeakMap(); // target -> Set of observers (keeps them alive)
        const registerLayoutObserver = (observer) => {
            if (layoutObserverRefs.has(observer)) return;
            const ref = new WeakRef(observer);
            layoutObserverRefs.set(observer, ref);
            layoutObservers.add(ref);
        };
        const unregisterLayoutObserver = (observer) => {
            const ref = layoutObserverRefs.get(observer);
            if (!ref) return;
            layoutObservers.delete(ref);
            layoutObserverRefs.delete(observer);
        };
        // The targets of one observer, with the state of each, held weakly
        class WeakTargets {
            #owner;
            #entries = []; // { ref: WeakRef(target), state }
            #entryOf = new WeakMap(); // target -> entry
            constructor(owner) {
                this.#owner = owner;
            }
            has(target) {
                return this.#entryOf.has(target);
            }
            set(target, state) {
                const existing = this.#entryOf.get(target);
                if (existing) {
                    existing.state = state;
                    return;
                }
                const entry = { ref: new WeakRef(target), state };
                this.#entryOf.set(target, entry);
                this.#entries.push(entry);
                let observers = observersOfTarget.get(target);
                if (!observers) observersOfTarget.set(target, (observers = new Set()));
                observers.add(this.#owner);
            }
            delete(target) {
                const entry = this.#entryOf.get(target);
                if (!entry) return;
                this.#entryOf.delete(target);
                this.#entries.splice(this.#entries.indexOf(entry), 1);
                this.#release(target);
            }
            clear() {
                for (const { ref } of this.#entries) {
                    const target = ref.deref();
                    if (target) this.#release(target);
                }
                this.#entries = [];
                this.#entryOf = new WeakMap();
            }
            // The live targets and their state (the dead ones are dropped)
            *[Symbol.iterator]() {
                this.#entries = this.#entries.filter(({ ref }) => ref.deref() !== undefined);
                for (const { ref, state } of [...this.#entries]) {
                    const target = ref.deref();
                    if (target) yield [target, state];
                }
            }
            #release(target) {
                const observers = observersOfTarget.get(target);
                if (!observers) return;
                observers.delete(this.#owner);
                if (observers.size === 0) observersOfTarget.delete(target);
            }
        }
        const rect = (x, y, width, height) => new DOMRectReadOnly(x, y, width, height);
        const parseMargin = (margin) => {
            const parts = String(margin ?? "0px").trim().split(/\s+/);
            const values = parts.map((part) => {
                const match = /^(-?[\d.]+)(px|%)?$/.exec(part);
                if (!match) {
                    throw new DOMException("rootMargin must be specified in pixels or percent.", "SyntaxError");
                }
                return { value: Number(match[1]), percent: match[2] === "%" };
            });
            const [top, right = top, bottom = top, left = right] = values;
            return { top, right, bottom, left };
        };
        const resolveMargin = ({ value, percent }, size) => (percent ? (value * size) / 100 : value);

        class IntersectionObserver {
            #callback;
            #targets = new WeakTargets(this);
            #margin;
            #queue = [];
            constructor(callback, options = {}) {
                if (typeof callback !== "function") {
                    throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.");
                }
                this.#callback = callback;
                this.#margin = parseMargin(options.rootMargin);
                const thresholds = options.threshold === undefined ? [0] : [].concat(options.threshold).map(Number);
                if (thresholds.some((t) => !(t >= 0 && t <= 1))) {
                    throw new RangeError("Threshold values must be numbers between 0 and 1");
                }
                Object.defineProperties(this, {
                    root: { value: options.root ?? null, enumerable: true },
                    rootMargin: { value: String(options.rootMargin ?? "0px"), enumerable: true },
                    thresholds: { value: Object.freeze(thresholds.sort((a, b) => a - b)), enumerable: true },
                });
            }
            observe(target) {
                if (this.#targets.has(target)) return;
                // -2: never reported, so the first update always notifies
                this.#targets.set(target, { thresholdIndex: -2, intersecting: false });
                registerLayoutObserver(this);
                __blitz_observe_layout();
            }
            unobserve(target) {
                this.#targets.delete(target);
            }
            disconnect() {
                this.#targets.clear();
                unregisterLayoutObserver(this);
            }
            takeRecords() {
                const records = this.#queue;
                this.#queue = [];
                return records;
            }
            #rootBounds() {
                let bounds;
                if (this.root && this.root.nodeType === 1) {
                    bounds = this.root.getBoundingClientRect();
                } else {
                    bounds = rect(0, 0, innerWidth, innerHeight);
                }
                const m = this.#margin;
                const top = bounds.top - resolveMargin(m.top, bounds.height);
                const left = bounds.left - resolveMargin(m.left, bounds.width);
                const bottom = bounds.bottom + resolveMargin(m.bottom, bounds.height);
                const right = bounds.right + resolveMargin(m.right, bounds.width);
                return rect(left, top, Math.max(0, right - left), Math.max(0, bottom - top));
            }
            // The records since the last look, and the call that reports
            // them (null if there are none)
            gather() {
                const rootBounds = this.#rootBounds();
                const time = performance.now();
                for (const [target, state] of this.#targets) {
                    const box = target.isConnected ? target.getBoundingClientRect() : rect(0, 0, 0, 0);
                    const left = Math.max(box.left, rootBounds.left);
                    const top = Math.max(box.top, rootBounds.top);
                    const right = Math.min(box.right, rootBounds.right);
                    const bottom = Math.min(box.bottom, rootBounds.bottom);
                    // Edge-adjacent boxes intersect (with zero area)
                    const intersecting = target.isConnected && right >= left && bottom >= top;
                    const intersection = intersecting ? rect(left, top, right - left, bottom - top) : rect(0, 0, 0, 0);
                    const targetArea = box.width * box.height;
                    const ratio = !intersecting ? 0
                        : targetArea > 0 ? (intersection.width * intersection.height) / targetArea
                        : 1;
                    const thresholdIndex = intersecting
                        ? this.thresholds.filter((t) => t <= ratio).length
                        : -1;
                    if (thresholdIndex === state.thresholdIndex && intersecting === state.intersecting) continue;
                    state.thresholdIndex = thresholdIndex;
                    state.intersecting = intersecting;
                    this.#queue.push({
                        time,
                        rootBounds,
                        boundingClientRect: box,
                        intersectionRect: intersection,
                        isIntersecting: intersecting,
                        intersectionRatio: ratio,
                        target,
                    });
                }
                const records = this.takeRecords();
                return records.length ? () => this.#callback.call(this, records, this) : null;
            }
        }

        // The number of ancestors of `node`, through shadow roots: the
        // `ResizeObserver` loop goes deeper at each round
        const depthOf = (node) => {
            let depth = 0;
            for (let parent = node.parentNode || node.host; parent; parent = parent.parentNode || parent.host) depth++;
            return depth;
        };
        const boxSizes = (target) => {
            const box = target.getBoundingClientRect();
            const style = getComputedStyle(target);
            const px = (name) => parseFloat(style.getPropertyValue(name)) || 0;
            const padding = {
                top: px("padding-top"), right: px("padding-right"),
                bottom: px("padding-bottom"), left: px("padding-left"),
            };
            const border = {
                top: px("border-top-width"), right: px("border-right-width"),
                bottom: px("border-bottom-width"), left: px("border-left-width"),
            };
            const content = {
                width: Math.max(0, box.width - padding.left - padding.right - border.left - border.right),
                height: Math.max(0, box.height - padding.top - padding.bottom - border.top - border.bottom),
            };
            return { border: { width: box.width, height: box.height }, content, padding };
        };
        class ResizeObserver {
            #callback;
            #targets = new WeakTargets(this);
            constructor(callback) {
                if (typeof callback !== "function") {
                    throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'ResizeObserverCallback'.");
                }
                this.#callback = callback;
            }
            observe(target, options = {}) {
                // The size last reported: none yet (0x0 is not reported)
                this.#targets.set(target, { box: options.box ?? "content-box", width: 0, height: 0 });
                registerLayoutObserver(this);
                __blitz_observe_layout();
            }
            unobserve(target) {
                this.#targets.delete(target);
            }
            disconnect() {
                this.#targets.clear();
                unregisterLayoutObserver(this);
            }
            // The size changes of the targets deeper than `depth`, and the
            // call that reports them (null if there are none); `skipped`
            // says whether shallower targets changed too, `shallowest` is
            // the depth of the shallowest target reported
            gather(depth) {
                const entries = [];
                let shallowest = Infinity;
                let skipped = false;
                for (const [target, state] of this.#targets) {
                    const sizes = target.isConnected
                        ? boxSizes(target)
                        : { border: { width: 0, height: 0 }, content: { width: 0, height: 0 }, padding: { top: 0, left: 0 } };
                    const observed = state.box === "border-box" ? sizes.border : sizes.content;
                    if (observed.width === state.width && observed.height === state.height) continue;
                    const targetDepth = depthOf(target);
                    if (targetDepth <= depth) {
                        skipped = true;
                        continue;
                    }
                    shallowest = Math.min(shallowest, targetDepth);
                    state.width = observed.width;
                    state.height = observed.height;
                    const size = (s) => Object.freeze([Object.freeze({ inlineSize: s.width, blockSize: s.height })]);
                    entries.push({
                        target,
                        contentRect: rect(sizes.padding.left, sizes.padding.top, sizes.content.width, sizes.content.height),
                        contentBoxSize: size(sizes.content),
                        borderBoxSize: size(sizes.border),
                        devicePixelContentBoxSize: size({
                            width: Math.round(sizes.content.width * devicePixelRatio),
                            height: Math.round(sizes.content.height * devicePixelRatio),
                        }),
                    });
                }
                const deliver = entries.length ? () => this.#callback.call(this, entries, this) : null;
                return { deliver, shallowest, skipped };
            }
        }

        globalThis.IntersectionObserver = IntersectionObserver;
        globalThis.ResizeObserver = ResizeObserver;
        // The live layout observers, in the order they started observing
        const liveLayoutObservers = () => {
            const live = [];
            for (const ref of [...layoutObservers]) {
                const observer = ref.deref();
                if (observer) live.push(observer);
                else layoutObservers.delete(ref);
            }
            return live;
        };
        // An observer whose measuring throws reports the error, and the
        // others still look
        const reportLater = (error) => queueMicrotask(() => {
            throw error;
        });
        // `[calls, shallowest, skipped]` for the `ResizeObserver` round at `depth`
        globalThis.__blitz_gather_resize_observations = function (depth) {
            const calls = [];
            let shallowest = Infinity;
            let skipped = false;
            for (const observer of liveLayoutObservers()) {
                if (!(observer instanceof ResizeObserver)) continue;
                try {
                    const gathered = observer.gather(depth);
                    skipped ||= gathered.skipped;
                    if (gathered.deliver) {
                        calls.push(gathered.deliver);
                        shallowest = Math.min(shallowest, gathered.shallowest);
                    }
                } catch (error) {
                    reportLater(error);
                }
            }
            return [calls, shallowest, skipped];
        };
        // The calls of the `IntersectionObserver`s with records
        globalThis.__blitz_gather_intersection_observations = function () {
            const calls = [];
            for (const observer of liveLayoutObservers()) {
                if (!(observer instanceof IntersectionObserver)) continue;
                try {
                    const deliver = observer.gather();
                    if (deliver) calls.push(deliver);
                } catch (error) {
                    reportLater(error);
                }
            }
            return calls;
        };
    }

    // Reflected content attributes (`link.rel`, `img.alt`, `script.async`...).
    // All elements share one prototype, so each property is defined on every
    // element; properties with a native implementation are left alone.
    {
        const elementProto = Object.getPrototypeOf(document.createElement("div"));
        const reflect = (prop, get, set) => {
            if (Object.prototype.hasOwnProperty.call(elementProto, prop)) return;
            Object.defineProperty(elementProto, prop, { get, set, configurable: true, enumerable: true });
        };
        const strings = {
            rel: "rel", alt: "alt", title: "title", lang: "lang", dir: "dir", name: "name",
            target: "target", download: "download", media: "media", as: "as",
            integrity: "integrity", hreflang: "hreflang", sizes: "sizes", srcset: "srcset",
            accept: "accept", autocomplete: "autocomplete", inputMode: "inputmode",
            enterKeyHint: "enterkeyhint", pattern: "pattern", min: "min", max: "max", step: "step",
            htmlFor: "for", label: "label", charset: "charset", httpEquiv: "http-equiv",
            referrerPolicy: "referrerpolicy", nonce: "nonce", slot: "slot", role: "role",
            loading: "loading", decoding: "decoding", accessKey: "accesskey", rev: "rev",
            useMap: "usemap", wrap: "wrap", scope: "scope", abbr: "abbr", headers: "headers",
            dateTime: "datetime", cite: "cite", shape: "shape", coords: "coords",
            ping: "ping", allow: "allow", sandbox: "sandbox", kind: "kind", srclang: "srclang",
            enctype: "enctype", method: "method", formMethod: "formmethod", popover: "popover",
        };
        for (const [prop, attr] of Object.entries(strings)) {
            reflect(prop,
                function () { return this.getAttribute(attr) ?? ""; },
                function (value) { this.setAttribute(attr, String(value)); });
        }
        const booleans = {
            defer: "defer", noModule: "nomodule", readOnly: "readonly",
            required: "required", multiple: "multiple", selected: "selected", open: "open",
            controls: "controls", autoplay: "autoplay", loop: "loop", muted: "muted",
            playsInline: "playsinline", noValidate: "novalidate", formNoValidate: "formnovalidate",
            reversed: "reversed", isMap: "ismap", default: "default", inert: "inert",
            allowFullscreen: "allowfullscreen", noShade: "noshade", defaultChecked: "checked",
            defaultSelected: "selected",
        };
        for (const [prop, attr] of Object.entries(booleans)) {
            reflect(prop,
                function () { return this.hasAttribute(attr); },
                function (value) { if (value) this.setAttribute(attr, ""); else this.removeAttribute(attr); });
        }
        // `script.async` also reads the script's "force async" flag, on for
        // scripts made by `createElement`: they are async unless set to false
        // (inserted scripts that are not async run in insertion order)
        reflect("async",
            function () {
                return this.hasAttribute("async") || (this.localName === "script" && __blitz_script_force_async(this));
            },
            function (value) {
                if (this.localName === "script") __blitz_set_script_force_async(this, false);
                if (value) this.setAttribute("async", ""); else this.removeAttribute("async");
            });
        // Enumerated attributes whose missing/invalid value is `null`
        const nullable = { crossOrigin: "crossorigin" };
        for (const [prop, attr] of Object.entries(nullable)) {
            reflect(prop,
                function () {
                    const value = this.getAttribute(attr);
                    if (value === null) return null;
                    return value.toLowerCase() === "use-credentials" ? "use-credentials" : "anonymous";
                },
                function (value) { if (value === null) this.removeAttribute(attr); else this.setAttribute(attr, String(value)); });
        }
        // URLs, resolved against the document's URL
        const urls = { src: "src", action: "action", formAction: "formaction", poster: "poster", data: "data", longDesc: "longdesc" };
        for (const [prop, attr] of Object.entries(urls)) {
            reflect(prop,
                function () {
                    const value = this.getAttribute(attr);
                    if (value === null) return "";
                    try { return new URL(value, location.href).href; } catch (e) { return value; }
                },
                function (value) { this.setAttribute(attr, String(value)); });
        }
        // Integers, with their default when missing or invalid
        const focusableByDefault = new Set(["A", "AREA", "BUTTON", "INPUT", "SELECT", "TEXTAREA", "IFRAME", "SUMMARY"]);
        const integers = {
            tabIndex: ["tabindex", (el) => (focusableByDefault.has(el.tagName) ? 0 : -1)],
            maxLength: ["maxlength", () => -1], minLength: ["minlength", () => -1],
            size: ["size", (el) => (el.tagName === "SELECT" ? 0 : 20)],
            rows: ["rows", (el) => (el.tagName === "TEXTAREA" ? 2 : 0)], cols: ["cols", () => 20],
            colSpan: ["colspan", () => 1], rowSpan: ["rowspan", () => 1], span: ["span", () => 1],
            start: ["start", () => 1], border: ["border", () => 0],
        };
        for (const [prop, [attr, fallback]] of Object.entries(integers)) {
            reflect(prop,
                function () {
                    const value = parseInt(this.getAttribute(attr) ?? "", 10);
                    return Number.isNaN(value) ? fallback(this) : value;
                },
                function (value) { this.setAttribute(attr, String(Math.trunc(Number(value)) || 0)); });
        }
        // `draggable`, `spellcheck`, `contentEditable`, `translate`
        reflect("draggable",
            function () {
                const value = this.getAttribute("draggable");
                if (value !== null) return value === "true";
                return this.tagName === "IMG" || (this.tagName === "A" && this.hasAttribute("href"));
            },
            function (value) { this.setAttribute("draggable", value ? "true" : "false"); });
        reflect("spellcheck",
            function () { return this.getAttribute("spellcheck") !== "false"; },
            function (value) { this.setAttribute("spellcheck", value ? "true" : "false"); });
        reflect("translate",
            function () { return this.getAttribute("translate") !== "no"; },
            function (value) { this.setAttribute("translate", value ? "yes" : "no"); });
        reflect("contentEditable",
            function () {
                const value = this.getAttribute("contenteditable");
                if (value === null) return "inherit";
                return value === "" ? "true" : value.toLowerCase();
            },
            function (value) {
                if (String(value).toLowerCase() === "inherit") this.removeAttribute("contenteditable");
                else this.setAttribute("contenteditable", String(value));
            });
        reflect("isContentEditable",
            function () {
                for (let el = this; el && el.nodeType === 1; el = el.parentNode) {
                    const value = el.getAttribute("contenteditable");
                    if (value === "" || value === "true" || value === "plaintext-only") return true;
                    if (value === "false") return false;
                }
                return false;
            });
        // `relList` (a read-only token list view of `rel`)
        reflect("relList",
            function () {
                const tokens = (this.getAttribute("rel") || "").split(/\s+/).filter(Boolean);
                return Object.assign(tokens.slice(), {
                    contains: (token) => tokens.includes(String(token)),
                    supports: (token) => ["stylesheet", "preload", "modulepreload", "prefetch", "icon"].includes(String(token).toLowerCase()),
                    value: tokens.join(" "),
                });
            });
    }
