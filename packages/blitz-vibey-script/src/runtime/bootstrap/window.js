    // `location`: its URL fields stay consistent with each other. Assigning
    // `href` (or `pathname`, `search`...) and calling `assign`/`replace`/`reload`
    // ask the embedder to navigate (`__blitz_navigate`), as a link click does;
    // changing only the fragment stays in the document and fires `hashchange`.
    // `history.pushState`/`replaceState` update it without navigating.
    const updateLocationFromUrl = (() => {
        const values = {};
        for (const name of ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash", "origin"]) {
            values[name] = location[name];
        }
        const setValues = (url) => {
            values.href = url.href;
            values.protocol = url.protocol;
            values.host = url.host;
            values.hostname = url.hostname;
            values.port = url.port;
            values.origin = url.origin;
            values.pathname = url.pathname;
            values.search = url.search;
            values.hash = url.hash;
        };
        const resolve = (value) => new URL(String(value), values.href);
        const withoutHash = (href) => href.split("#")[0];
        const navigate = (url) => {
            if (url.hash !== "" && withoutHash(url.href) === withoutHash(values.href)) {
                // Fragment navigation: scroll to the target, no new document
                const oldURL = values.href;
                setValues(url);
                const id = decodeURIComponent(url.hash.slice(1));
                const target = document.getElementById(id)
                    || (document.getElementsByName ? document.getElementsByName(id)[0] : null);
                if (target && typeof target.scrollIntoView === "function") target.scrollIntoView();
                if (oldURL !== url.href) {
                    setTimeout(() => {
                        globalThis.dispatchEvent(new HashChangeEvent("hashchange", { oldURL, newURL: url.href }));
                    }, 0);
                }
                return;
            }
            __blitz_navigate(url.href);
        };
        Object.defineProperty(location, "href", {
            get() { return values.href; },
            set(value) { navigate(resolve(value)); },
            enumerable: true,
            configurable: true,
        });
        for (const name of ["protocol", "host", "hostname", "port", "pathname", "search", "hash"]) {
            Object.defineProperty(location, name, {
                get() { return values[name]; },
                set(value) {
                    const url = new URL(values.href);
                    url[name] = value;
                    navigate(url);
                },
                enumerable: true,
                configurable: true,
            });
        }
        Object.defineProperty(location, "origin", {
            get() { return values.origin; },
            enumerable: true,
            configurable: true,
        });
        const methods = {
            assign(url) { navigate(resolve(url)); },
            replace(url) { navigate(resolve(url)); },
            reload() { __blitz_navigate(withoutHash(values.href)); },
        };
        for (const [name, fn] of Object.entries(methods)) {
            Object.defineProperty(location, name, { value: fn, writable: true, configurable: true });
        }
        return (url) => {
            try {
                setValues(resolve(url));
            } catch (e) {
                // Unresolvable URL (e.g. no base): leave location unchanged
            }
        };
    })();

    // `window.history`: an in-memory History implementation, sufficient for
    // SPA routers (e.g. React Router): `state`, `pushState`/`replaceState`
    // (which update `location`) and no-op `go`/`back`/`forward`. There is no
    // real session history, so `popstate` events are never fired.
    if (typeof globalThis.history === "undefined") {
        let historyState = null;
        globalThis.history = {
            length: 1,
            scrollRestoration: "auto",
            get state() {
                return historyState;
            },
            pushState(state, _unused, url) {
                historyState = state;
                if (url !== undefined && url !== null) updateLocationFromUrl(url);
            },
            replaceState(state, _unused, url) {
                historyState = state;
                if (url !== undefined && url !== null) updateLocationFromUrl(url);
            },
            go() { compatUse("history.go"); },
            back() { compatUse("history.go"); },
            forward() { compatUse("history.go"); },
        };
    }

    if (typeof globalThis.queueMicrotask !== "function") {
        globalThis.queueMicrotask = function (callback) {
            Promise.resolve().then(callback);
        };
    }
