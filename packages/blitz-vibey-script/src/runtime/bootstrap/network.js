    // Networking: `fetch()`, `Request`, `Response` and `XMLHttpRequest`.
    //
    // Requests go to the embedder's network (`__blitz_net_start`) and their
    // responses come back on the event loop (`__blitz_net_complete`). Without a
    // network only GET and HEAD work, synchronously through the document's
    // fetcher (`__blitz_fetch_sync`). Cross-origin requests follow CORS: the
    // `Origin` header is sent, non-simple requests are preflighted with
    // `OPTIONS`, and responses are only readable if the server allows it.
    // Bodies are bytes; there is no streaming (a response arrives whole).
    {
        const encoder = new TextEncoder();
        const decoder = new TextDecoder();
        const blobBytes = globalThis.__blitz_blob_bytes;
        const streamDisturbed = globalThis.__blitz_stream_disturbed ?? (() => false);
        delete globalThis.__blitz_stream_disturbed;
        const isStream = (value) => typeof ReadableStream === "function" && value instanceof ReadableStream;
        // All the chunks of a stream, as one Uint8Array.
        const readAllBytes = (stream) => {
            const reader = stream.getReader();
            const parts = [];
            let total = 0;
            const next = () => reader.read().then(({ value, done }) => {
                if (done) return concatBytes(parts);
                let bytes;
                if (value instanceof ArrayBuffer) bytes = new Uint8Array(value);
                else if (ArrayBuffer.isView(value)) bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
                else throw new TypeError("Body stream chunks must be Uint8Array");
                // A body that never ends would use up the memory.
                total += bytes.length;
                if (total > 512 * 1024 * 1024) {
                    reader.cancel().catch(() => {});
                    throw new RangeError("The body is too large to read at once");
                }
                parts.push(bytes);
                return next();
            });
            return next();
        };

        // Requests waiting for `__blitz_net_complete`, by id
        const pending = new Map();
        Object.defineProperty(globalThis, "__blitz_net_complete", {
            value(id, ok, status, statusText, url, headers, body) {
                const done = pending.get(id);
                if (!done) return;
                pending.delete(id);
                done(ok
                    ? { status, statusText, url, headers, body: new Uint8Array(body) }
                    : { error: String(status) });
            },
        });

        const statusTexts = { 200: "OK", 404: "Not Found" };
        // Start a request. `onDone` receives `{status, statusText, url, headers,
        // body}` (headers as `[name, value]` pairs) or `{error}`. Returns a
        // function which cancels the request.
        const startRequest = (method, url, headers, bytes, onDone) => {
            if (__blitz_net_available()) {
                const body = bytes === null ? null : bytes.slice().buffer;
                const id = __blitz_net_start(method, url, headers, body);
                pending.set(id, onDone);
                return () => {
                    if (pending.delete(id)) __blitz_net_abort(id);
                };
            }
            let cancelled = false;
            let result;
            try {
                result = requestSync(method, url);
            } catch (error) {
                result = { error: error && error.message ? error.message : String(error) };
            }
            queueMicrotask(() => {
                if (!cancelled) onDone(result);
            });
            return () => {
                cancelled = true;
            };
        };
        // A GET or HEAD request through the document's fetcher
        const requestSync = (method, url) => {
            if (method !== "GET" && method !== "HEAD") {
                throw new TypeError(`${method} requests are not supported without a network`);
            }
            const [status, resolvedUrl, text] = __blitz_fetch_sync(url);
            return {
                status,
                statusText: statusTexts[status] ?? "",
                url: resolvedUrl,
                headers: [],
                body: method === "HEAD" ? new Uint8Array(0) : encoder.encode(text),
            };
        };

        const concatBytes = (parts) => {
            const out = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
            let offset = 0;
            for (const part of parts) {
                out.set(part, offset);
                offset += part.length;
            }
            return out;
        };
        const copyBytes = (view) => new Uint8Array(view.buffer.slice(view.byteOffset, view.byteOffset + view.byteLength));
        const escapeFormName = (name) =>
            String(name).replace(/\r/g, "%0D").replace(/\n/g, "%0A").replace(/"/g, "%22");
        const normalizeNewlines = (text) => String(text).replace(/\r\n|\r|\n/g, "\r\n");
        const encodeMultipart = (formData) => {
            const boundary = "----BlitzFormBoundary" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
            const parts = [];
            for (const [name, value] of formData) {
                let head = `--${boundary}\r\nContent-Disposition: form-data; name="${escapeFormName(normalizeNewlines(name))}"`;
                if (value instanceof Blob) {
                    const filename = value instanceof File ? value.name : "blob";
                    head += `; filename="${escapeFormName(filename)}"\r\nContent-Type: ${value.type || "application/octet-stream"}\r\n\r\n`;
                    parts.push(encoder.encode(head), blobBytes(value), encoder.encode("\r\n"));
                } else {
                    parts.push(encoder.encode(`${head}\r\n\r\n${normalizeNewlines(value)}\r\n`));
                }
            }
            parts.push(encoder.encode(`--${boundary}--\r\n`));
            return [concatBytes(parts), `multipart/form-data; boundary=${boundary}`];
        };
        // A body init as `[bytes, contentType]` (both may be null)
        const extractBody = (body) => {
            if (body === null || body === undefined) return [null, null];
            // A third element: the body is a stream, read when consumed.
            if (isStream(body)) return [null, null, body];
            if (typeof body === "string") return [encoder.encode(body), "text/plain;charset=UTF-8"];
            if (body instanceof URLSearchParams) {
                return [encoder.encode(body.toString()), "application/x-www-form-urlencoded;charset=UTF-8"];
            }
            if (body instanceof Blob) return [blobBytes(body).slice(), body.type || null];
            if (body instanceof FormData) return encodeMultipart(body);
            if (body instanceof ArrayBuffer) return [new Uint8Array(body.slice(0)), null];
            if (ArrayBuffer.isView(body)) return [copyBytes(body), null];
            if (typeof Document === "function" && body instanceof Document) {
                const html = body.documentElement ? body.documentElement.outerHTML : "";
                return [encoder.encode(html), "text/html;charset=UTF-8"];
            }
            return [encoder.encode(String(body)), "text/plain;charset=UTF-8"];
        };
        // `input` resolved against the document URL
        const resolveUrl = (input) => {
            try {
                return new URL(String(input), location.href).href;
            } catch {
                return new URL(String(input)).href;
            }
        };
        const mimeEssence = (contentType) => String(contentType ?? "").split(";")[0].trim().toLowerCase();
        const parseUrlEncoded = (bytes) => {
            const formData = new FormData();
            for (const [name, value] of new URLSearchParams(decoder.decode(bytes))) formData.append(name, value);
            return formData;
        };

        // CORS
        const originOf = (url) => {
            try {
                return new URL(url).origin;
            } catch {
                return "null";
            }
        };
        const schemeOf = (url) => String(url).slice(0, String(url).indexOf(":") + 1).toLowerCase();
        // Whether `url` is same-origin with the document. `data:` URLs and
        // (from `file:` documents) `file:` URLs are treated as same-origin.
        const isSameOrigin = (url) => {
            const scheme = schemeOf(url);
            if (scheme === "data:") return true;
            if (scheme === "file:") return location.protocol === "file:";
            const origin = originOf(url);
            return origin !== "null" && origin === location.origin;
        };
        const forbiddenHeaders = new Set([
            "accept-charset", "accept-encoding", "access-control-request-headers",
            "access-control-request-method", "connection", "content-length", "cookie",
            "cookie2", "date", "dnt", "expect", "host", "keep-alive", "origin", "referer",
            "set-cookie", "te", "trailer", "transfer-encoding", "upgrade", "via",
        ]);
        const isForbiddenHeader = (name) =>
            forbiddenHeaders.has(name) || name.startsWith("proxy-") || name.startsWith("sec-");
        const simpleMethods = new Set(["GET", "HEAD", "POST"]);
        const simpleContentTypes = new Set(["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"]);
        const isSafelistedHeader = (name, value) => {
            switch (name) {
                case "accept":
                case "accept-language":
                case "content-language":
                    return true;
                case "content-type":
                    return simpleContentTypes.has(mimeEssence(value));
                case "range":
                    return /^bytes=\d*-\d*$/.test(String(value).trim());
                default:
                    return false;
            }
        };
        const safelistedResponseHeaders = new Set([
            "cache-control", "content-language", "content-length", "content-type",
            "expires", "last-modified", "pragma",
        ]);
        const headerOf = (raw, name) => {
            const values = raw.headers.filter(([n]) => n === name).map(([, v]) => v);
            return values.length ? values.join(", ") : null;
        };
        const listOf = (value) =>
            value === null ? [] : value.split(",").map((item) => item.trim().toLowerCase()).filter(Boolean);
        const corsAllows = (raw, credentials) => {
            const allowed = headerOf(raw, "access-control-allow-origin");
            if (allowed === null) return false;
            if (allowed.trim() === "*") return !credentials;
            if (allowed.trim() !== location.origin) return false;
            return !credentials || headerOf(raw, "access-control-allow-credentials") === "true";
        };
        const corsError = (url, why) => {
            const message = `Access to resource at '${url}' from origin '${location.origin}' has been blocked by CORS policy: ${why}`;
            console.error(message);
            return new TypeError("Failed to fetch");
        };

        // Run a request (`{method, url, headers, bytes, mode, credentials,
        // redirect}`, with `headers` a `Headers`), following CORS. Resolves to
        // `{status, statusText, url, headers, body, type}` with the headers the
        // page may read. `handle.cancel` is set to cancel the network request in
        // progress.
        const runRequest = (request, handle) => {
            const send = (method, url, headers, bytes) => new Promise((resolve, reject) => {
                // Cancelled before this step started
                if (handle.settled) {
                    reject(new DOMException("The request was cancelled.", "AbortError"));
                    return;
                }
                handle.cancel = startRequest(method, url, headers, bytes, (result) => {
                    if (result.error !== undefined) reject(new TypeError(`Failed to fetch ${url}: ${result.error}`));
                    else resolve(result);
                });
            });
            const { method, url, mode } = request;
            const crossOrigin = !isSameOrigin(url);
            const credentials = request.credentials === "include";
            if (crossOrigin && mode === "same-origin") {
                return Promise.reject(new TypeError(`Failed to fetch ${url}: cross-origin request in same-origin mode`));
            }
            if (crossOrigin && mode === "no-cors" && !simpleMethods.has(method)) {
                return Promise.reject(new TypeError(`Failed to fetch: '${method}' is unsupported in no-cors mode`));
            }
            const headers = [];
            for (const [name, value] of request.headers) {
                if (!isForbiddenHeader(name)) headers.push([name, value]);
            }
            const cors = crossOrigin && mode !== "no-cors";
            if (crossOrigin && (cors || (method !== "GET" && method !== "HEAD"))) {
                headers.push(["origin", location.origin]);
            }

            let ready = Promise.resolve();
            const unsafeHeaders = headers
                .filter(([name, value]) => name !== "origin" && !isSafelistedHeader(name, value))
                .map(([name]) => name);
            if (cors && (!simpleMethods.has(method) || unsafeHeaders.length)) {
                const preflight = [
                    ["origin", location.origin],
                    ["access-control-request-method", method],
                ];
                if (unsafeHeaders.length) {
                    preflight.push(["access-control-request-headers", [...new Set(unsafeHeaders)].sort().join(",")]);
                }
                ready = send("OPTIONS", url, preflight, null).then((raw) => {
                    if (raw.status < 200 || raw.status > 299) throw corsError(url, "the preflight request failed.");
                    if (!corsAllows(raw, credentials)) throw corsError(url, "no allowed origin in the preflight response.");
                    const methods = listOf(headerOf(raw, "access-control-allow-methods"));
                    const methodAllowed = simpleMethods.has(method) || methods.includes(method.toLowerCase())
                        || (!credentials && methods.includes("*"));
                    if (!methodAllowed) throw corsError(url, `method ${method} is not allowed.`);
                    const allowedHeaders = listOf(headerOf(raw, "access-control-allow-headers"));
                    const wildcard = !credentials && allowedHeaders.includes("*");
                    for (const name of unsafeHeaders) {
                        if (!allowedHeaders.includes(name) && !(wildcard && name !== "authorization")) {
                            throw corsError(url, `request header ${name} is not allowed.`);
                        }
                    }
                });
            }
            return ready.then(() => send(method, url, headers, request.bytes)).then((raw) => {
                if (request.redirect === "error" && raw.url !== url) {
                    throw new TypeError(`Failed to fetch ${url}: redirected`);
                }
                if (cors && !corsAllows(raw, credentials)) {
                    throw corsError(url, "no 'Access-Control-Allow-Origin' header allows this origin.");
                }
                const visible = raw.headers.filter(([name]) => name !== "set-cookie" && name !== "set-cookie2");
                if (!crossOrigin) return { ...raw, headers: visible, type: "basic" };
                if (!cors) {
                    return { status: 0, statusText: "", url: "", headers: [], body: new Uint8Array(0), type: "opaque" };
                }
                const exposed = listOf(headerOf(raw, "access-control-expose-headers"));
                const exposeAll = !credentials && exposed.includes("*");
                const headersOut = visible.filter(([name]) =>
                    exposeAll || safelistedResponseHeaders.has(name) || exposed.includes(name));
                return { ...raw, headers: headersOut, type: "cors" };
            });
        };

        // The same request, run synchronously on the network (synchronous
        // `XMLHttpRequest`), with the same CORS rules. Returns `undefined` if
        // the network cannot block (then only GET/HEAD work, via the fetcher).
        const runRequestSync = (request) => {
            const sendSync = (method, url, headers, bytes) => {
                const raw = __blitz_net_sync(method, url, headers, bytes === null ? null : bytes.slice().buffer);
                if (raw === undefined) return undefined;
                if (raw.error !== undefined) throw new TypeError(`Failed to fetch ${url}: ${raw.error}`);
                return { status: raw.status, statusText: raw.statusText, url: raw.url, headers: raw.headers, body: new Uint8Array(raw.body) };
            };
            const { method, url } = request;
            const crossOrigin = !isSameOrigin(url);
            const credentials = request.credentials === "include";
            const headers = [];
            for (const [name, value] of request.headers) {
                if (!isForbiddenHeader(name)) headers.push([name, value]);
            }
            if (crossOrigin) headers.push(["origin", location.origin]);
            const unsafeHeaders = headers
                .filter(([name, value]) => name !== "origin" && !isSafelistedHeader(name, value))
                .map(([name]) => name);
            if (crossOrigin && (!simpleMethods.has(method) || unsafeHeaders.length)) {
                const preflight = [["origin", location.origin], ["access-control-request-method", method]];
                if (unsafeHeaders.length) {
                    preflight.push(["access-control-request-headers", [...new Set(unsafeHeaders)].sort().join(",")]);
                }
                const raw = sendSync("OPTIONS", url, preflight, null);
                if (raw === undefined) return undefined;
                if (raw.status < 200 || raw.status > 299) throw corsError(url, "the preflight request failed.");
                if (!corsAllows(raw, credentials)) throw corsError(url, "no allowed origin in the preflight response.");
                const methods = listOf(headerOf(raw, "access-control-allow-methods"));
                if (!simpleMethods.has(method) && !methods.includes(method.toLowerCase()) && !(!credentials && methods.includes("*"))) {
                    throw corsError(url, `method ${method} is not allowed.`);
                }
                const allowedHeaders = listOf(headerOf(raw, "access-control-allow-headers"));
                for (const name of unsafeHeaders) {
                    if (!allowedHeaders.includes(name) && !(!credentials && allowedHeaders.includes("*") && name !== "authorization")) {
                        throw corsError(url, `request header ${name} is not allowed.`);
                    }
                }
            }
            const raw = sendSync(method, url, headers, request.bytes);
            if (raw === undefined) return undefined;
            if (crossOrigin && !corsAllows(raw, credentials)) {
                throw corsError(url, "no 'Access-Control-Allow-Origin' header allows this origin.");
            }
            const visible = raw.headers.filter(([name]) => name !== "set-cookie" && name !== "set-cookie2");
            if (!crossOrigin) return { ...raw, headers: visible, type: "basic" };
            const exposed = listOf(headerOf(raw, "access-control-expose-headers"));
            const exposeAll = !credentials && exposed.includes("*");
            return {
                ...raw,
                headers: visible.filter(([name]) => exposeAll || safelistedResponseHeaders.has(name) || exposed.includes(name)),
                type: "cors",
            };
        };

        // `Request` and `Response` share the body methods; their state lives here
        const internals = new WeakMap();
        const stateOf = (object) => {
            const state = internals.get(object);
            if (!state) throw new TypeError("Illegal invocation");
            return state;
        };
        const isBodyUsed = (state) => state.bodyUsed || Boolean(state.stream && streamDisturbed(state.stream));
        const consumeBody = (object) => {
            const state = stateOf(object);
            if (isBodyUsed(state)) return Promise.reject(new TypeError("Body has already been consumed."));
            if (state.stream) {
                if (state.stream.locked) return Promise.reject(new TypeError("Body stream is locked."));
                return readAllBytes(state.stream);
            }
            state.bodyUsed = true;
            return Promise.resolve(state.bytes ?? new Uint8Array(0));
        };
        // `body`: the same stream every time, made on first use.
        const bodyStream = (state) => {
            if (state.stream) return state.stream;
            if (state.bytes === null || state.bytes === undefined) return null;
            if (typeof ReadableStream === "function") {
                const bytes = state.bytes;
                state.stream = new ReadableStream({
                    type: "bytes",
                    start(controller) {
                        if (bytes.length) controller.enqueue(bytes.slice());
                        controller.close();
                    },
                });
                return state.stream;
            }
            // A minimal stream: one chunk with the whole body
            return {
                locked: false,
                getReader() {
                    let read = false;
                    return {
                        read() {
                            state.bodyUsed = true;
                            if (read) return Promise.resolve({ done: true, value: undefined });
                            read = true;
                            return Promise.resolve({ done: false, value: state.bytes });
                        },
                        cancel() {
                            read = true;
                            return Promise.resolve();
                        },
                        releaseLock() {},
                        closed: Promise.resolve(),
                    };
                },
                cancel() {
                    state.bodyUsed = true;
                    return Promise.resolve();
                },
            };
        };
        const bodyMethods = {
            get body() {
                return bodyStream(stateOf(this));
            },
            get bodyUsed() {
                return isBodyUsed(stateOf(this));
            },
            arrayBuffer() {
                return consumeBody(this).then((bytes) => bytes.slice().buffer);
            },
            bytes() {
                return consumeBody(this).then((bytes) => bytes.slice());
            },
            text() {
                return consumeBody(this).then((bytes) => decoder.decode(bytes));
            },
            json() {
                return this.text().then((text) => JSON.parse(text));
            },
            blob() {
                const type = stateOf(this).headers.get("content-type") ?? "";
                return consumeBody(this).then((bytes) => new Blob([bytes], { type }));
            },
            formData() {
                const type = mimeEssence(stateOf(this).headers.get("content-type"));
                return consumeBody(this).then((bytes) => {
                    if (type === "application/x-www-form-urlencoded") return parseUrlEncoded(bytes);
                    throw new TypeError("formData() only supports application/x-www-form-urlencoded bodies");
                });
            },
        };
        const addBodyMethods = (Class) => {
            for (const name of Object.getOwnPropertyNames(bodyMethods)) {
                Object.defineProperty(Class.prototype, name, {
                    ...Object.getOwnPropertyDescriptor(bodyMethods, name),
                    enumerable: false,
                });
            }
        };

        const normalizedMethods = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
        const normalizeMethod = (method) => {
            const name = String(method);
            if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(name)) {
                throw new TypeError(`'${name}' is not a valid HTTP method.`);
            }
            const upper = name.toUpperCase();
            if (upper === "CONNECT" || upper === "TRACE" || upper === "TRACK") {
                throw new TypeError(`'${name}' HTTP method is unsupported.`);
            }
            return normalizedMethods.includes(upper) ? upper : name;
        };

        class Request {
            constructor(input, init = undefined) {
                const options = init ?? {};
                const source = input instanceof Request ? stateOf(input) : null;
                let url;
                if (source) {
                    url = source.url;
                } else {
                    try {
                        url = resolveUrl(input);
                    } catch {
                        throw new TypeError(`Failed to construct 'Request': Invalid URL ${String(input)}`);
                    }
                }
                const method = options.method !== undefined ? normalizeMethod(options.method) : source ? source.method : "GET";
                const headers = new Headers(options.headers ?? source?.headers);
                let bytes = null;
                let requestStream = null;
                if (options.body !== undefined && options.body !== null) {
                    if (method === "GET" || method === "HEAD") {
                        throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body.");
                    }
                    const [body, contentType, stream] = extractBody(options.body);
                    bytes = body;
                    requestStream = stream ?? null;
                    if (contentType !== null && !headers.has("content-type")) headers.set("content-type", contentType);
                } else if (source && options.body === undefined) {
                    if (source.bodyUsed) throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a Request object that has already been used.");
                    bytes = source.bytes;
                    requestStream = source.stream ?? null;
                }
                internals.set(this, {
                    url,
                    method,
                    headers,
                    bytes,
                    stream: requestStream,
                    bodyUsed: false,
                    signal: options.signal ?? source?.signal ?? new AbortController().signal,
                    mode: options.mode ?? source?.mode ?? "cors",
                    credentials: options.credentials ?? source?.credentials ?? "same-origin",
                    cache: options.cache ?? source?.cache ?? "default",
                    redirect: options.redirect ?? source?.redirect ?? "follow",
                    referrer: "about:client",
                    referrerPolicy: options.referrerPolicy ?? source?.referrerPolicy ?? "",
                    integrity: options.integrity ?? source?.integrity ?? "",
                    keepalive: Boolean(options.keepalive ?? source?.keepalive),
                });
            }
            get url() { return stateOf(this).url; }
            get method() { return stateOf(this).method; }
            get headers() { return stateOf(this).headers; }
            get signal() { return stateOf(this).signal; }
            get mode() { return stateOf(this).mode; }
            get credentials() { return stateOf(this).credentials; }
            get cache() { return stateOf(this).cache; }
            get redirect() { return stateOf(this).redirect; }
            get referrer() { return stateOf(this).referrer; }
            get referrerPolicy() { return stateOf(this).referrerPolicy; }
            get integrity() { return stateOf(this).integrity; }
            get keepalive() { return stateOf(this).keepalive; }
            get destination() { return ""; }
            clone() {
                if (isBodyUsed(stateOf(this))) throw new TypeError("Failed to execute 'clone' on 'Request': Request body is already used");
                return new Request(this);
            }
        }
        addBodyMethods(Request);

        const nullBodyStatuses = [101, 103, 204, 205, 304];
        const redirectStatuses = [301, 302, 303, 307, 308];
        class Response {
            constructor(body = null, init = undefined) {
                const options = init ?? {};
                const status = options.status === undefined ? 200 : Number(options.status);
                if (!Number.isInteger(status) || status < 200 || status > 599) {
                    throw new RangeError(`Failed to construct 'Response': The status provided (${status}) is outside the range [200, 599].`);
                }
                const headers = new Headers(options.headers);
                const [bytes, contentType, stream] = extractBody(body);
                if ((bytes !== null || stream) && nullBodyStatuses.includes(status)) {
                    throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body");
                }
                if (contentType !== null && !headers.has("content-type")) headers.set("content-type", contentType);
                internals.set(this, {
                    status,
                    statusText: options.statusText === undefined ? "" : String(options.statusText),
                    headers,
                    bytes,
                    stream: stream ?? null,
                    bodyUsed: false,
                    url: "",
                    type: "default",
                    redirected: false,
                });
            }
            get status() { return stateOf(this).status; }
            get ok() {
                const { status } = stateOf(this);
                return status >= 200 && status <= 299;
            }
            get statusText() { return stateOf(this).statusText; }
            get headers() { return stateOf(this).headers; }
            get url() { return stateOf(this).url; }
            get type() { return stateOf(this).type; }
            get redirected() { return stateOf(this).redirected; }
            clone() {
                const state = stateOf(this);
                if (isBodyUsed(state)) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
                const copy = new Response(null);
                let stream = null;
                if (state.stream) [state.stream, stream] = state.stream.tee();
                internals.set(copy, { ...state, stream, headers: new Headers(state.headers) });
                return copy;
            }
            static error() {
                const response = new Response(null);
                Object.assign(stateOf(response), { status: 0, type: "error" });
                return response;
            }
            static json(data, init = undefined) {
                const text = JSON.stringify(data);
                if (text === undefined) throw new TypeError("Failed to execute 'json' on 'Response': The data is not JSON serializable");
                const response = new Response(text, init);
                const headers = new Headers(init?.headers);
                if (!headers.has("content-type")) response.headers.set("content-type", "application/json");
                return response;
            }
            static redirect(url, status = 302) {
                if (!redirectStatuses.includes(status)) throw new RangeError("Failed to execute 'redirect' on 'Response': Invalid status code");
                const response = new Response(null, { status });
                response.headers.set("location", resolveUrl(url));
                return response;
            }
        }
        addBodyMethods(Response);

        // A `Response` for what `runRequest` resolved to
        const responseFrom = (raw, request) => {
            const response = new Response(null);
            const headers = new Headers();
            for (const [name, value] of raw.headers) headers.append(name, value);
            Object.assign(stateOf(response), {
                status: raw.status,
                statusText: raw.statusText,
                headers,
                bytes: request.method === "HEAD" || nullBodyStatuses.includes(raw.status) ? null : raw.body,
                url: raw.url,
                type: raw.type,
                redirected: raw.type !== "opaque" && raw.url !== "" && raw.url !== request.url,
            });
            return response;
        };

        globalThis.Request = Request;
        globalThis.Response = Response;
        globalThis.fetch = function fetch(input, init = undefined) {
            let request;
            try {
                request = stateOf(new Request(input, init));
            } catch (error) {
                return Promise.reject(error);
            }
            const { signal } = request;
            if (signal.aborted) return Promise.reject(signal.reason);
            return new Promise((resolve, reject) => {
                const handle = { cancel: null, settled: false };
                const settle = (callback, value) => {
                    if (handle.settled) return;
                    handle.settled = true;
                    signal.removeEventListener("abort", onAbort);
                    callback(value);
                };
                const onAbort = () => {
                    if (handle.cancel) handle.cancel();
                    settle(reject, signal.reason);
                };
                signal.addEventListener("abort", onAbort);
                // A streamed request body is read whole first.
                const body = request.stream
                    ? readAllBytes(request.stream).then((bytes) => { request.bytes = bytes; request.stream = null; })
                    : Promise.resolve();
                body.then(() => runRequest(request, handle)).then(
                    (raw) => settle(resolve, responseFrom(raw, request)),
                    (error) => settle(reject, error),
                );
            });
        };

        // XMLHttpRequest
        class XMLHttpRequestEventTarget extends EventTarget {
            constructor() {
                super();
                for (const name of ["onloadstart", "onprogress", "onabort", "onerror", "onload", "ontimeout", "onloadend"]) this[name] = null;
            }
        }
        class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
        const UNSENT = 0, OPENED = 1, HEADERS_RECEIVED = 2, LOADING = 3, DONE = 4;
        const progress = (target, type, loaded = 0, total = 0) =>
            target.dispatchEvent(new ProgressEvent(type, { lengthComputable: total > 0, loaded, total }));

        class XMLHttpRequest extends XMLHttpRequestEventTarget {
            #state = UNSENT;
            #method = "GET";
            #url = "";
            #async = true;
            #headers = new Headers();
            #sent = false;
            #handle = null;
            #timer = null;
            #response = null;
            #failed = false;
            #responseType = "";
            #timeout = 0;
            #withCredentials = false;
            #overrideMime = null;
            #upload = new XMLHttpRequestUpload();
            #cached = undefined;

            constructor() {
                super();
                this.onreadystatechange = null;
            }
            get readyState() { return this.#state; }
            get upload() { return this.#upload; }
            get timeout() { return this.#timeout; }
            set timeout(value) { this.#timeout = Math.max(0, Number(value) || 0); }
            get withCredentials() { return this.#withCredentials; }
            set withCredentials(value) {
                if (this.#sent) throw new DOMException("The value may only be set if the object's state is UNSENT or OPENED.", "InvalidStateError");
                this.#withCredentials = Boolean(value);
            }
            get responseType() { return this.#responseType; }
            set responseType(value) {
                if (this.#state === LOADING || this.#state === DONE) {
                    throw new DOMException("The response type cannot be set if the object's state is LOADING or DONE.", "InvalidStateError");
                }
                if (["", "arraybuffer", "blob", "document", "json", "text"].includes(value)) this.#responseType = value;
            }

            open(method, url, async = true) {
                method = normalizeMethod(method);
                let parsed;
                try {
                    parsed = resolveUrl(url);
                } catch {
                    throw new DOMException(`Failed to execute 'open' on 'XMLHttpRequest': Invalid URL`, "SyntaxError");
                }
                this.#cancel();
                this.#method = method;
                this.#url = parsed;
                this.#async = arguments.length < 3 || Boolean(async);
                this.#headers = new Headers();
                this.#sent = false;
                this.#response = null;
                this.#failed = false;
                this.#cached = undefined;
                if (this.#state !== OPENED) {
                    this.#state = OPENED;
                    this.dispatchEvent(new Event("readystatechange"));
                }
            }
            setRequestHeader(name, value) {
                if (this.#state !== OPENED || this.#sent) {
                    throw new DOMException("The object's state must be OPENED.", "InvalidStateError");
                }
                const key = String(name).toLowerCase();
                if (!isForbiddenHeader(key)) this.#headers.append(key, String(value).trim());
            }
            send(body = null) {
                if (this.#state !== OPENED || this.#sent) {
                    throw new DOMException("The object's state must be OPENED.", "InvalidStateError");
                }
                const method = this.#method;
                let [bytes, contentType] = method === "GET" || method === "HEAD" ? [null, null] : extractBody(body);
                if (contentType !== null && !this.#headers.has("content-type")) this.#headers.set("content-type", contentType);
                if (!this.#async) {
                    let raw;
                    try {
                        raw = __blitz_net_available()
                            ? runRequestSync({
                                method,
                                url: this.#url,
                                headers: this.#headers,
                                bytes,
                                credentials: this.#withCredentials ? "include" : "same-origin",
                            })
                            : undefined;
                        if (raw === undefined) raw = { ...requestSync(method, this.#url), type: "basic" };
                    } catch (error) {
                        this.#finish(null, "error");
                        throw new DOMException(`Failed to execute 'send' on 'XMLHttpRequest': ${error.message ?? error}`, "NetworkError");
                    }
                    this.#finish(raw, null);
                    return;
                }
                this.#sent = true;
                progress(this, "loadstart");
                const uploading = bytes !== null && bytes.length > 0;
                if (uploading) progress(this.#upload, "loadstart", 0, bytes.length);
                const handle = { cancel: null, settled: false };
                this.#handle = handle;
                if (this.#timeout > 0) {
                    this.#timer = setTimeout(() => {
                        if (handle.settled) return;
                        handle.settled = true;
                        if (handle.cancel) handle.cancel();
                        this.#finish(null, "timeout");
                    }, this.#timeout);
                }
                const request = {
                    method,
                    url: this.#url,
                    headers: this.#headers,
                    bytes,
                    mode: "cors",
                    credentials: this.#withCredentials ? "include" : "same-origin",
                    redirect: "follow",
                };
                runRequest(request, handle).then(
                    (raw) => {
                        if (handle.settled) return;
                        handle.settled = true;
                        clearTimeout(this.#timer);
                        if (uploading) {
                            progress(this.#upload, "progress", bytes.length, bytes.length);
                            progress(this.#upload, "load", bytes.length, bytes.length);
                            progress(this.#upload, "loadend", bytes.length, bytes.length);
                        }
                        this.#finish(raw, null);
                    },
                    () => {
                        if (handle.settled) return;
                        handle.settled = true;
                        clearTimeout(this.#timer);
                        this.#finish(null, "error");
                    },
                );
            }
            // Move to DONE with a response, or with a network error of the given kind
            #finish(raw, failure) {
                this.#sent = false;
                this.#handle = null;
                if (failure !== null) {
                    this.#failed = true;
                    this.#response = null;
                    this.#state = DONE;
                    this.dispatchEvent(new Event("readystatechange"));
                    progress(this, failure);
                    progress(this, "loadend");
                    return;
                }
                const headers = new Headers();
                for (const [name, value] of raw.headers) headers.append(name, value);
                this.#response = { ...raw, headers, body: this.#method === "HEAD" ? new Uint8Array(0) : raw.body };
                const total = this.#response.body.length;
                this.#state = HEADERS_RECEIVED;
                this.dispatchEvent(new Event("readystatechange"));
                this.#state = LOADING;
                this.dispatchEvent(new Event("readystatechange"));
                progress(this, "progress", total, total);
                this.#state = DONE;
                this.dispatchEvent(new Event("readystatechange"));
                progress(this, "load", total, total);
                progress(this, "loadend", total, total);
            }
            #cancel() {
                const handle = this.#handle;
                if (handle && !handle.settled) {
                    handle.settled = true;
                    if (handle.cancel) handle.cancel();
                }
                clearTimeout(this.#timer);
                this.#handle = null;
            }
            abort() {
                const active = this.#sent;
                this.#cancel();
                if (active) this.#finish(null, "abort");
                if (this.#state === DONE) {
                    this.#state = UNSENT;
                    this.#response = null;
                }
            }
            get status() {
                return this.#response && this.#state >= HEADERS_RECEIVED ? this.#response.status : 0;
            }
            get statusText() {
                return this.#response && this.#state >= HEADERS_RECEIVED ? this.#response.statusText : "";
            }
            get responseURL() {
                return this.#response ? this.#response.url : "";
            }
            getResponseHeader(name) {
                if (!this.#response || this.#state < HEADERS_RECEIVED) return null;
                return this.#response.headers.get(String(name));
            }
            getAllResponseHeaders() {
                if (!this.#response || this.#state < HEADERS_RECEIVED) return "";
                let text = "";
                for (const [name, value] of this.#response.headers) text += `${name}: ${value}\r\n`;
                return text;
            }
            overrideMimeType(mime) {
                if (this.#state === LOADING || this.#state === DONE) {
                    throw new DOMException("The object's state must not be LOADING or DONE.", "InvalidStateError");
                }
                this.#overrideMime = String(mime);
            }
            #mime() {
                return this.#overrideMime ?? this.#response?.headers.get("content-type") ?? "text/xml";
            }
            get responseText() {
                if (this.#responseType !== "" && this.#responseType !== "text") {
                    throw new DOMException("The value is only accessible if the object's 'responseType' is '' or 'text'.", "InvalidStateError");
                }
                if (!this.#response || this.#state < LOADING) return "";
                return decoder.decode(this.#response.body);
            }
            get responseXML() {
                if (this.#responseType !== "" && this.#responseType !== "document") {
                    throw new DOMException("The value is only accessible if the object's 'responseType' is '' or 'document'.", "InvalidStateError");
                }
                return this.#document();
            }
            #document() {
                if (!this.#response || this.#state !== DONE || typeof DOMParser !== "function") return null;
                const type = mimeEssence(this.#mime());
                const parsable = type === "text/html" || type.endsWith("/xml") || type.endsWith("+xml");
                if (!parsable) return null;
                try {
                    return new DOMParser().parseFromString(decoder.decode(this.#response.body), type === "text/html" ? "text/html" : "application/xml");
                } catch {
                    return null;
                }
            }
            get response() {
                const type = this.#responseType;
                if (type === "" || type === "text") return this.responseText;
                if (!this.#response || this.#state !== DONE) return null;
                if (this.#cached !== undefined) return this.#cached;
                const bytes = this.#response.body;
                switch (type) {
                    case "arraybuffer":
                        this.#cached = bytes.slice().buffer;
                        break;
                    case "blob":
                        this.#cached = new Blob([bytes], { type: this.#mime() });
                        break;
                    case "json":
                        try {
                            this.#cached = JSON.parse(decoder.decode(bytes));
                        } catch {
                            this.#cached = null;
                        }
                        break;
                    case "document":
                        this.#cached = this.#document();
                        break;
                }
                return this.#cached;
            }
        }
        for (const [name, value] of Object.entries({ UNSENT, OPENED, HEADERS_RECEIVED, LOADING, DONE })) {
            Object.defineProperty(XMLHttpRequest, name, { value, enumerable: true });
            Object.defineProperty(XMLHttpRequest.prototype, name, { value, enumerable: true });
        }
        globalThis.XMLHttpRequestEventTarget = XMLHttpRequestEventTarget;
        globalThis.XMLHttpRequestUpload = XMLHttpRequestUpload;
        globalThis.XMLHttpRequest = XMLHttpRequest;
    }
