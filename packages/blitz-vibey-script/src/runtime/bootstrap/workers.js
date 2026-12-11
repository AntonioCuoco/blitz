// `Worker` and `SharedWorker`.
//
// The engine has one JavaScript thread, so a worker runs in this context, in
// a scope of its own: `self`, `postMessage`, `onmessage`, `importScripts`,
// `close`, `location` and `name` are the worker's, while `window`,
// `document` and the other page-only names are hidden (undefined), so code
// that checks where it runs sees a worker. Messages are structured clones,
// delivered in later tasks, as in browsers. The script runs inside a
// `with` block in a generator, so its `var`s and functions (and those of
// `importScripts`) live in one shared environment. Not supported: module
// workers that `import` (they get an `error` event) and real parallelism
// (a busy worker holds up the page).
(function () {
    if (typeof globalThis.Worker === "function") return;

    const pageOnly = [
        "window", "document", "parent", "top", "frames", "opener", "frameElement",
        "localStorage", "sessionStorage", "alert", "confirm", "prompt", "print",
        "customElements", "history", "screen", "visualViewport", "getComputedStyle",
        "requestAnimationFrame", "cancelAnimationFrame", "matchMedia",
    ];
    const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;
    // Runs code sent with `next(code)` in the worker scope; replies
    // `{ error }` or `{ onmessage }` (a top-level `function onmessage`).
    const makeRunner = new GeneratorFunction("__scope", "__hide", `
        let __code = yield;
        for (;;) {
            let __reply;
            with (__scope) {
                try {
                    eval(__code);
                    __hide.on = true;
                    __reply = { onmessage: typeof onmessage === "function" ? onmessage : null };
                } catch (__error) {
                    __reply = { error: __error };
                } finally {
                    __hide.on = false;
                }
            }
            __code = yield __reply;
        }
    `);

    const resolveUrl = (url) => {
        try {
            return new URL(String(url)).href;
        } catch {
            return new URL(String(url), document.baseURI).href;
        }
    };
    // The script text, as a promise.
    const loadScript = (href) => {
        if (href.startsWith("blob:")) {
            const text = typeof __blitz_blob_text === "function" ? __blitz_blob_text(href) : null;
            return text === null ? Promise.reject(new Error(`Failed to load worker script ${href}`)) : Promise.resolve(text);
        }
        return fetch(href).then((response) => {
            if (!response.ok) throw new Error(`Failed to load worker script ${href} (${response.status})`);
            return response.text();
        });
    };
    const loadScriptSync = (href) => {
        if (href.startsWith("blob:")) {
            const text = __blitz_blob_text(href);
            if (text === null) throw new DOMException(`Failed to load ${href}`, "NetworkError");
            return text;
        }
        const xhr = new XMLHttpRequest();
        xhr.open("GET", href, false);
        xhr.send();
        if (xhr.status < 200 || xhr.status > 299) throw new DOMException(`Failed to load ${href}`, "NetworkError");
        return xhr.responseText;
    };
    const checkOrigin = (href) => {
        const url = new URL(href);
        if (url.protocol === "blob:" || url.protocol === "data:") return;
        if (url.origin !== location.origin) {
            throw new DOMException(`Failed to construct 'Worker': Script at '${href}' cannot be accessed from origin '${location.origin}'.`, "SecurityError");
        }
    };
    const usesModules = (code) => /(^|[\n;])\s*(import\s*[\w{*"'`]|export\s+[\w{*])/.test(code);
    const workerLocation = (href) => {
        const u = new URL(href);
        const loc = {};
        for (const key of ["href", "origin", "protocol", "host", "hostname", "port", "pathname", "search", "hash"]) loc[key] = u[key];
        loc.toString = () => u.href;
        return Object.freeze(loc);
    };

    // A message to listeners: `onmessage` and `addEventListener` ones. A
    // throwing listener becomes an `error` event at the worker object.
    const deliver = (target, event, onError) => {
        const handler = target[`on${event.type}`];
        const list = (target.__listeners.get(event.type) ?? []).slice();
        for (const callback of [...list, ...(typeof handler === "function" ? [handler] : [])]) {
            try {
                if (typeof callback === "function") callback.call(target, event);
                else if (callback && typeof callback.handleEvent === "function") callback.handleEvent(event);
            } catch (error) {
                onError(error);
            }
        }
    };
    const listenable = (object) => {
        Object.defineProperty(object, "__listeners", { value: new Map() });
        object.addEventListener = function addEventListener(type, callback) {
            if (callback == null) return;
            const list = this.__listeners.get(String(type)) ?? [];
            if (!list.includes(callback)) list.push(callback);
            this.__listeners.set(String(type), list);
        };
        object.removeEventListener = function removeEventListener(type, callback) {
            const list = this.__listeners.get(String(type)) ?? [];
            const i = list.indexOf(callback);
            if (i !== -1) list.splice(i, 1);
        };
        object.dispatchEvent = function dispatchEvent(event) {
            deliver(this, event, (error) => queueMicrotask(() => { throw error; }));
            return !event.defaultPrevented;
        };
        return object;
    };

    // One running worker script: its scope, timers and runner.
    const startScope = (href, name, reportError) => {
        const state = { closed: false, timers: new Set() };
        const scope = listenable({});
        const hide = { on: false };
        const proxy = new Proxy(scope, {
            has(target, key) {
                if (key === Symbol.unscopables) return false;
                if (hide.on && key === "onmessage") return false;
                return key in target || pageOnly.includes(key);
            },
            get(target, key) {
                if (key === Symbol.unscopables) return undefined;
                if (key in target) return target[key];
                return pageOnly.includes(key) ? undefined : globalThis[key];
            },
            set(target, key, value) {
                target[key] = value;
                return true;
            },
        });
        const runner = makeRunner(proxy, hide);
        runner.next();
        const run = (code) => {
            const reply = runner.next(code).value;
            if (reply.error !== undefined) throw reply.error;
            if (reply.onmessage && scope.onmessage === null) scope.onmessage = reply.onmessage;
        };
        const guard = (callback) => (...args) => {
            if (state.closed) return;
            try {
                if (typeof callback === "function") callback(...args);
                else run(String(callback));
            } catch (error) {
                reportError(error);
            }
        };
        Object.assign(scope, {
            self: proxy,
            globalThis: proxy,
            name,
            location: workerLocation(href),
            onmessage: null,
            onconnect: null,
            onmessageerror: null,
            onerror: null,
            importScripts(...urls) {
                for (const url of urls) run(loadScriptSync(new URL(String(url), href).href));
            },
            close() {
                state.closed = true;
                for (const id of state.timers) clearTimeout(id);
            },
            setTimeout(callback, delay, ...args) {
                const id = setTimeout(() => {
                    state.timers.delete(id);
                    guard(callback)(...args);
                }, delay);
                state.timers.add(id);
                return id;
            },
            clearTimeout(id) {
                state.timers.delete(id);
                clearTimeout(id);
            },
            setInterval(callback, delay, ...args) {
                const id = setInterval(() => guard(callback)(...args), delay);
                state.timers.add(id);
                return id;
            },
            clearInterval(id) {
                state.timers.delete(id);
                clearInterval(id);
            },
        });
        return { scope, proxy, state, run };
    };

    const errorEvent = (error) =>
        new ErrorEvent("error", { message: String(error && error.message ? `Uncaught ${error.name}: ${error.message}` : error), error, cancelable: true });

    class Worker extends EventTarget {
        #worker = null;
        #queue = [];
        #terminated = false;
        constructor(url, options = undefined) {
            super();
            compatUse("Worker");
            if (url === undefined) throw new TypeError("Failed to construct 'Worker': 1 argument required, but only 0 present.");
            const href = resolveUrl(url);
            checkOrigin(href);
            const type = options && options.type !== undefined ? String(options.type) : "classic";
            const name = options && options.name !== undefined ? String(options.name) : "";
            this.onmessage = null;
            this.onmessageerror = null;
            this.onerror = null;
            const fail = (error) => {
                if (this.#terminated) return;
                const event = errorEvent(error);
                this.dispatchEvent(event);
                if (!event.defaultPrevented) console.error(event.message);
            };
            loadScript(href).then(
                (code) => {
                    if (this.#terminated) return;
                    if (type === "module" && usesModules(code)) {
                        throw new Error("Module workers with import/export are not supported yet");
                    }
                    const worker = startScope(href, name, (error) => fail(error));
                    worker.scope.postMessage = (message, transfer) => {
                        const data = structuredClone(message, Array.isArray(transfer) ? { transfer } : transfer);
                        setTimeout(() => {
                            if (this.#terminated) return;
                            this.dispatchEvent(new MessageEvent("message", { data }));
                        }, 0);
                    };
                    this.#worker = worker;
                    try {
                        worker.run(code);
                    } catch (error) {
                        fail(error);
                    }
                    for (const data of this.#queue.splice(0)) this.#send(data);
                },
                (error) => setTimeout(() => fail(error), 0),
            ).catch((error) => setTimeout(() => fail(error), 0));
        }
        #send(data) {
            const worker = this.#worker;
            setTimeout(() => {
                if (this.#terminated || worker.state.closed) return;
                deliver(worker.scope, new MessageEvent("message", { data }), (error) => {
                    const event = errorEvent(error);
                    this.dispatchEvent(event);
                    if (!event.defaultPrevented) console.error(event.message);
                });
            }, 0);
        }
        postMessage(message, transfer = undefined) {
            if (this.#terminated) return;
            const data = structuredClone(message, Array.isArray(transfer) ? { transfer } : transfer);
            if (this.#worker) this.#send(data);
            else this.#queue.push(data);
        }
        terminate() {
            this.#terminated = true;
            if (this.#worker) this.#worker.scope.close();
        }
    }

    // SharedWorker: one scope per URL and name, a MessagePort per connection.
    const shared = new Map();
    class SharedWorker extends EventTarget {
        #port;
        constructor(url, options = undefined) {
            super();
            compatUse("SharedWorker");
            const href = resolveUrl(url);
            checkOrigin(href);
            const name = typeof options === "string" ? options : options && options.name !== undefined ? String(options.name) : "";
            this.onerror = null;
            const channel = new MessageChannel();
            this.#port = channel.port1;
            const keyName = `${href}\n${name}`;
            const fail = (error) => {
                const event = errorEvent(error);
                this.dispatchEvent(event);
                if (!event.defaultPrevented) console.error(event.message);
            };
            let entry = shared.get(keyName);
            if (!entry) {
                entry = { ready: null, worker: null };
                shared.set(keyName, entry);
                entry.ready = loadScript(href).then((code) => {
                    entry.worker = startScope(href, name, fail);
                    entry.worker.run(code);
                });
            }
            entry.ready.then(
                () => setTimeout(() => {
                    deliver(entry.worker.scope, new MessageEvent("connect", { ports: [channel.port2], data: "" }), fail);
                }, 0),
                (error) => setTimeout(() => fail(error), 0),
            );
        }
        get port() { return this.#port; }
    }

    globalThis.Worker = Worker;
    globalThis.SharedWorker = SharedWorker;
})();
