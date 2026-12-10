// Streams (WHATWG Streams Standard): ReadableStream, WritableStream,
// TransformStream, the queuing strategies, TextEncoderStream/TextDecoderStream,
// CompressionStream/DecompressionStream and Blob.prototype.stream.
// `network.js` builds `Response.body` on top of them and reads streamed bodies.
//
// Simplifications: a TransformStream does not hold its writable side back
// until its readable side is read (chunks wait in the readable queue);
// byte streams are default streams whose chunks are byte views, with a
// basic `byobRequest` (autoAllocateChunkSize) and a BYOB reader that copies.
(function () {
    if (typeof globalThis.ReadableStream === "function") return;

    const KEY = Symbol("internal");
    const handled = (promise) => {
        promise.catch(() => {});
        return promise;
    };
    const deferred = () => {
        let resolve, reject;
        const promise = new Promise((res, rej) => {
            resolve = res;
            reject = rej;
        });
        return { promise, resolve, reject };
    };
    // Call an optional method of a user object; a throw becomes a rejection.
    const callPromise = (object, name, args) => {
        try {
            const method = object == null ? undefined : object[name];
            if (method === undefined || method === null) return Promise.resolve(undefined);
            if (typeof method !== "function") throw new TypeError(`${name} is not a function`);
            return Promise.resolve(method.apply(object, args));
        } catch (error) {
            return Promise.reject(error);
        }
    };
    const strategyOf = (strategy, defaultHwm) => {
        const s = strategy ?? {};
        const hwm = s.highWaterMark === undefined ? defaultHwm : Number(s.highWaterMark);
        if (Number.isNaN(hwm) || hwm < 0) throw new RangeError("Invalid highWaterMark");
        const size = s.size === undefined ? () => 1 : s.size;
        if (typeof size !== "function") throw new TypeError("size must be a function");
        return { hwm, size };
    };
    const isByteView = (chunk) => ArrayBuffer.isView(chunk);
    const byteLength = (chunk) => (chunk && typeof chunk.byteLength === "number" ? chunk.byteLength : 1);

    class CountQueuingStrategy {
        constructor(init) {
            if (!init || init.highWaterMark === undefined) throw new TypeError("highWaterMark is required");
            Object.defineProperty(this, "highWaterMark", { value: Number(init.highWaterMark), enumerable: true });
        }
        get size() { return function size() { return 1; }; }
    }
    class ByteLengthQueuingStrategy {
        constructor(init) {
            if (!init || init.highWaterMark === undefined) throw new TypeError("highWaterMark is required");
            Object.defineProperty(this, "highWaterMark", { value: Number(init.highWaterMark), enumerable: true });
        }
        get size() { return function size(chunk) { return chunk.byteLength; }; }
    }

    // ---------------------------------------------------------------- readable
    const readables = new WeakMap(); // stream -> state
    const controllers = new WeakMap(); // controller -> state
    const readableState = (stream) => {
        const state = readables.get(stream);
        if (!state) throw new TypeError("Illegal invocation");
        return state;
    };

    const desiredSize = (state) => {
        if (state.state === "errored") return null;
        if (state.state === "closed") return 0;
        return state.hwm - state.queueTotal;
    };
    const finishClose = (state) => {
        state.state = "closed";
        const reader = state.reader;
        if (!reader) return;
        for (const request of reader.requests.splice(0)) request.resolve({ value: undefined, done: true });
        reader.closed.resolve(undefined);
    };
    const errorReadable = (state, error) => {
        if (state.state !== "readable") return;
        state.state = "errored";
        state.storedError = error;
        state.queue = [];
        state.queueTotal = 0;
        const reader = state.reader;
        if (!reader) return;
        for (const request of reader.requests.splice(0)) request.reject(error);
        reader.closed.reject(error);
    };
    const shouldPull = (state) => {
        if (state.state !== "readable" || state.closeRequested || !state.started) return false;
        if (state.reader && state.reader.requests.length > 0) return true;
        return desiredSize(state) > 0;
    };
    const callPullIfNeeded = (state) => {
        if (!shouldPull(state)) return;
        if (state.pulling) {
            state.pullAgain = true;
            return;
        }
        state.pulling = true;
        if (state.autoAllocate && !state.byobRequest) {
            const view = new Uint8Array(state.autoAllocate);
            state.byobRequest = {
                view,
                respond(bytesWritten) {
                    state.byobRequest = null;
                    enqueue(state, view.subarray(0, Number(bytesWritten)));
                },
                respondWithNewView(newView) {
                    state.byobRequest = null;
                    enqueue(state, newView);
                },
            };
        }
        callPromise(state.source, "pull", [state.controller]).then(
            () => {
                state.pulling = false;
                if (state.pullAgain) {
                    state.pullAgain = false;
                    callPullIfNeeded(state);
                }
            },
            (error) => errorReadable(state, error),
        );
    };
    const enqueue = (state, chunk) => {
        if (state.closeRequested || state.state !== "readable") {
            throw new TypeError("Failed to execute 'enqueue': Cannot enqueue a chunk into a closed or errored stream");
        }
        if (state.bytes && !isByteView(chunk)) {
            throw new TypeError("Failed to execute 'enqueue': chunk must be an ArrayBufferView");
        }
        state.byobRequest = null;
        const reader = state.reader;
        if (reader && reader.requests.length > 0 && state.queue.length === 0) {
            reader.requests.shift().resolve({ value: chunk, done: false });
        } else {
            let size;
            try {
                size = state.bytes ? chunk.byteLength : state.size(chunk);
                if (!(size >= 0) || size === Infinity) throw new RangeError("Invalid chunk size");
            } catch (error) {
                errorReadable(state, error);
                throw error;
            }
            state.queue.push({ value: chunk, size });
            state.queueTotal += size;
        }
        callPullIfNeeded(state);
    };
    const closeReadable = (state) => {
        if (state.closeRequested || state.state !== "readable") {
            throw new TypeError("Failed to execute 'close': The stream is not in a state that permits close");
        }
        state.closeRequested = true;
        if (state.queue.length === 0) finishClose(state);
    };
    // The next chunk, as a promise of `{ value, done }`.
    const readChunk = (state) => {
        state.disturbed = true;
        if (state.state === "closed") return Promise.resolve({ value: undefined, done: true });
        if (state.state === "errored") return Promise.reject(state.storedError);
        if (state.queue.length > 0) {
            const { value, size } = state.queue.shift();
            state.queueTotal -= size;
            if (state.queue.length === 0) state.queueTotal = 0;
            if (state.closeRequested && state.queue.length === 0) finishClose(state);
            else callPullIfNeeded(state);
            return Promise.resolve({ value, done: false });
        }
        const request = deferred();
        state.reader.requests.push(request);
        callPullIfNeeded(state);
        return request.promise;
    };
    const cancelReadable = (state, reason) => {
        state.disturbed = true;
        if (state.state === "closed") return Promise.resolve(undefined);
        if (state.state === "errored") return Promise.reject(state.storedError);
        state.queue = [];
        state.queueTotal = 0;
        finishClose(state);
        return callPromise(state.source, "cancel", [reason]).then(() => undefined);
    };

    class ReadableStreamDefaultController {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
        }
        get desiredSize() { return desiredSize(controllers.get(this)); }
        enqueue(chunk) { enqueue(controllers.get(this), chunk); }
        close() { closeReadable(controllers.get(this)); }
        error(error) { errorReadable(controllers.get(this), error); }
    }
    class ReadableByteStreamController extends ReadableStreamDefaultController {
        get byobRequest() { return controllers.get(this).byobRequest ?? null; }
    }

    const attachReader = (stream, reader) => {
        const state = readableState(stream);
        if (state.reader) throw new TypeError("Failed to execute 'getReader': ReadableStream is locked");
        const closed = deferred();
        handled(closed.promise);
        const internal = { stream, requests: [], closed };
        state.reader = internal;
        if (state.state === "closed") closed.resolve(undefined);
        if (state.state === "errored") closed.reject(state.storedError);
        readerInternals.set(reader, { state, internal });
    };
    const readerInternals = new WeakMap();
    const readerOf = (reader) => {
        const entry = readerInternals.get(reader);
        if (!entry) throw new TypeError("Illegal invocation");
        return entry;
    };
    const releaseReader = (reader) => {
        const entry = readerOf(reader);
        if (entry.state.reader !== entry.internal) return;
        const error = new TypeError("Reader was released");
        for (const request of entry.internal.requests.splice(0)) request.reject(error);
        entry.internal.closed.reject(error);
        const closed = deferred();
        handled(closed.promise);
        closed.reject(error);
        entry.internal.closed = closed;
        entry.state.reader = null;
    };
    const readerMethods = {
        get closed() { return readerOf(this).internal.closed.promise; },
        cancel(reason) {
            const entry = readerInternals.get(this);
            if (!entry || entry.state.reader !== entry.internal) return Promise.reject(new TypeError("Reader was released"));
            return cancelReadable(entry.state, reason);
        },
        releaseLock() { releaseReader(this); },
    };
    class ReadableStreamDefaultReader {
        constructor(stream) {
            if (!readables.has(stream)) throw new TypeError("Failed to construct 'ReadableStreamDefaultReader': parameter 1 is not of type 'ReadableStream'.");
            attachReader(stream, this);
        }
        read() {
            const entry = readerInternals.get(this);
            if (!entry || entry.state.reader !== entry.internal) return Promise.reject(new TypeError("Reader was released"));
            return readChunk(entry.state);
        }
    }
    class ReadableStreamBYOBReader {
        constructor(stream) {
            if (!readables.has(stream)) throw new TypeError("Failed to construct 'ReadableStreamBYOBReader': parameter 1 is not of type 'ReadableStream'.");
            attachReader(stream, this);
        }
        read(view) {
            const entry = readerInternals.get(this);
            if (!entry || entry.state.reader !== entry.internal) return Promise.reject(new TypeError("Reader was released"));
            if (!ArrayBuffer.isView(view) || view.byteLength === 0) {
                return Promise.reject(new TypeError("Failed to execute 'read': view must be a non-empty ArrayBufferView"));
            }
            const state = entry.state;
            const Ctor = view.constructor;
            const unit = Ctor.BYTES_PER_ELEMENT || 1;
            return readChunk(state).then(({ value, done }) => {
                if (done) return { value: new Ctor(view.buffer, view.byteOffset, 0), done: true };
                const source = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
                const target = new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
                const n = Math.min(source.length, target.length - (target.length % unit));
                target.set(source.subarray(0, n));
                if (n < source.length) {
                    const rest = source.slice(n);
                    state.queue.unshift({ value: rest, size: rest.byteLength });
                    state.queueTotal += rest.byteLength;
                    if (state.state === "closed") state.state = "readable";
                }
                return { value: new Ctor(view.buffer, view.byteOffset, n / unit), done: false };
            });
        }
    }
    for (const Reader of [ReadableStreamDefaultReader, ReadableStreamBYOBReader]) {
        for (const name of Object.getOwnPropertyNames(readerMethods)) {
            Object.defineProperty(Reader.prototype, name, Object.getOwnPropertyDescriptor(readerMethods, name));
        }
    }

    class ReadableStream {
        constructor(source = undefined, strategy = undefined) {
            const underlying = source ?? {};
            const bytes = underlying.type !== undefined && String(underlying.type) === "bytes";
            if (underlying.type !== undefined && !bytes) throw new TypeError(`Failed to construct 'ReadableStream': invalid type '${underlying.type}'`);
            const { hwm, size } = bytes ? { hwm: strategyOf(strategy, 0).hwm, size: byteLength } : strategyOf(strategy, 1);
            const controller = new (bytes ? ReadableByteStreamController : ReadableStreamDefaultController)(KEY);
            const state = {
                state: "readable",
                queue: [],
                queueTotal: 0,
                hwm,
                size,
                bytes,
                autoAllocate: bytes && underlying.autoAllocateChunkSize ? Number(underlying.autoAllocateChunkSize) : 0,
                byobRequest: null,
                source: underlying,
                controller,
                closeRequested: false,
                pulling: false,
                pullAgain: false,
                started: false,
                disturbed: false,
                storedError: undefined,
                reader: null,
            };
            readables.set(this, state);
            controllers.set(controller, state);
            let start;
            try {
                start = Promise.resolve(typeof underlying.start === "function" ? underlying.start(controller) : undefined);
            } catch (error) {
                throw error;
            }
            start.then(
                () => {
                    state.started = true;
                    callPullIfNeeded(state);
                },
                (error) => errorReadable(state, error),
            );
        }
        get locked() { return readableState(this).reader !== null; }
        cancel(reason) {
            const state = readables.get(this);
            if (!state) return Promise.reject(new TypeError("Illegal invocation"));
            if (state.reader) return Promise.reject(new TypeError("Failed to execute 'cancel': Cannot cancel a locked stream"));
            return cancelReadable(state, reason);
        }
        getReader(options = undefined) {
            const mode = options && options.mode;
            if (mode === undefined) return new ReadableStreamDefaultReader(this);
            if (String(mode) === "byob") return new ReadableStreamBYOBReader(this);
            throw new TypeError(`Failed to execute 'getReader': invalid mode '${mode}'`);
        }
        pipeThrough(transform, options = undefined) {
            if (!transform || !transform.writable || !transform.readable) {
                throw new TypeError("Failed to execute 'pipeThrough': parameter 1 must have 'readable' and 'writable'");
            }
            if (this.locked) throw new TypeError("Failed to execute 'pipeThrough': Cannot pipe a locked stream");
            handled(this.pipeTo(transform.writable, options));
            return transform.readable;
        }
        pipeTo(destination, options = undefined) {
            if (!readables.has(this)) return Promise.reject(new TypeError("Illegal invocation"));
            if (!writables.has(destination)) return Promise.reject(new TypeError("Failed to execute 'pipeTo': parameter 1 is not of type 'WritableStream'."));
            if (this.locked) return Promise.reject(new TypeError("Failed to execute 'pipeTo': Cannot pipe a locked stream"));
            if (destination.locked) return Promise.reject(new TypeError("Failed to execute 'pipeTo': Cannot pipe to a locked stream"));
            const { preventClose = false, preventAbort = false, preventCancel = false, signal } = options ?? {};
            const reader = this.getReader();
            const writer = destination.getWriter();
            return new Promise((resolve, reject) => {
                let finished = false;
                const finish = (error, failed) => {
                    if (finished) return;
                    finished = true;
                    if (signal) signal.removeEventListener("abort", onAbort);
                    reader.releaseLock();
                    writer.releaseLock();
                    if (failed) reject(error);
                    else resolve(undefined);
                };
                const onAbort = () => {
                    const reason = signal.reason;
                    const actions = [];
                    if (!preventAbort) actions.push(writer.abort(reason));
                    if (!preventCancel) actions.push(reader.cancel(reason));
                    Promise.allSettled(actions).then(() => finish(reason, true));
                };
                if (signal) {
                    if (signal.aborted) return onAbort();
                    signal.addEventListener("abort", onAbort);
                }
                // The destination failing cancels the source.
                writer.closed.then(undefined, (error) => {
                    if (finished) return;
                    const done = () => finish(error, true);
                    if (!preventCancel) reader.cancel(error).then(done, done);
                    else done();
                });
                const pump = () =>
                    writer.ready.then(() => reader.read()).then(({ value, done }) => {
                        if (finished) return;
                        if (done) {
                            if (preventClose) return finish();
                            return writer.close().then(() => finish(), (error) => finish(error, true));
                        }
                        handled(writer.write(value));
                        return pump();
                    });
                pump().catch((error) => {
                    if (finished) return;
                    // The source failing aborts the destination.
                    if (readableState(this).state === "errored" && !preventAbort) {
                        writer.abort(error).then(() => finish(error, true), () => finish(error, true));
                    } else {
                        finish(error, true);
                    }
                });
            });
        }
        tee() {
            const reader = this.getReader();
            let reading = false;
            let readAgain = false;
            const canceled = [false, false];
            const reasons = [undefined, undefined];
            const branchControllers = [];
            const cancelled = deferred();
            const pull = () => {
                if (reading) {
                    readAgain = true;
                    return Promise.resolve();
                }
                reading = true;
                reader.read().then(
                    ({ value, done }) => {
                        reading = false;
                        if (done) {
                            branchControllers.forEach((c, i) => { if (!canceled[i]) try { c.close(); } catch {} });
                            cancelled.resolve(undefined);
                            return;
                        }
                        branchControllers.forEach((c, i) => { if (!canceled[i]) try { c.enqueue(value); } catch {} });
                        if (readAgain) {
                            readAgain = false;
                            pull();
                        }
                    },
                    (error) => {
                        reading = false;
                        branchControllers.forEach((c) => { try { c.error(error); } catch {} });
                        cancelled.resolve(undefined);
                    },
                );
                return Promise.resolve();
            };
            const branch = (index) =>
                new ReadableStream({
                    start(controller) { branchControllers[index] = controller; },
                    pull,
                    cancel(reason) {
                        canceled[index] = true;
                        reasons[index] = reason;
                        if (canceled[0] && canceled[1]) {
                            reader.cancel(reasons).then(() => cancelled.resolve(undefined), (e) => cancelled.resolve(e));
                        }
                        return cancelled.promise;
                    },
                });
            return [branch(0), branch(1)];
        }
        values(options = undefined) {
            const reader = this.getReader();
            const preventCancel = Boolean(options && options.preventCancel);
            const iterator = {
                next() {
                    return reader.read().then((result) => {
                        if (result.done) reader.releaseLock();
                        return result;
                    });
                },
                return(value) {
                    const done = () => {
                        reader.releaseLock();
                        return { value, done: true };
                    };
                    return preventCancel ? Promise.resolve(done()) : reader.cancel(value).then(done);
                },
                [Symbol.asyncIterator]() { return this; },
            };
            return iterator;
        }
        [Symbol.asyncIterator](options) { return this.values(options); }
        static from(iterable) {
            if (readables.has(iterable)) return iterable;
            const method = iterable == null ? undefined : (iterable[Symbol.asyncIterator] ?? iterable[Symbol.iterator]);
            if (typeof method !== "function") throw new TypeError("Failed to execute 'from': parameter 1 is not iterable");
            const iterator = method.call(iterable);
            return new ReadableStream({
                pull(controller) {
                    return Promise.resolve(iterator.next()).then((result) => {
                        if (result.done) controller.close();
                        else return Promise.resolve(result.value).then((value) => controller.enqueue(value));
                    });
                },
                cancel(reason) {
                    return typeof iterator.return === "function" ? Promise.resolve(iterator.return(reason)).then(() => undefined) : undefined;
                },
            });
        }
    }

    // ---------------------------------------------------------------- writable
    const writables = new WeakMap();
    const writableState = (stream) => {
        const state = writables.get(stream);
        if (!state) throw new TypeError("Illegal invocation");
        return state;
    };
    const writableDesiredSize = (state) => {
        if (state.state === "errored" || state.state === "erroring") return null;
        if (state.state === "closed") return 0;
        return state.hwm - state.queueTotal;
    };
    const updateBackpressure = (state) => {
        const writer = state.writer;
        if (!writer || state.state !== "writable") return;
        const backpressure = !state.closeRequested && writableDesiredSize(state) <= 0;
        if (backpressure && !writer.waiting) {
            writer.ready = deferred();
            handled(writer.ready.promise);
            writer.waiting = true;
        } else if (!backpressure && writer.waiting) {
            writer.waiting = false;
            writer.ready.resolve(undefined);
        }
    };
    const errorWritable = (state, error) => {
        if (state.state === "errored" || state.state === "closed") return;
        state.state = "errored";
        state.storedError = error;
        for (const item of state.queue.splice(0)) item.reject(error);
        state.queueTotal = 0;
        if (state.closeRequest) {
            state.closeRequest.reject(error);
            state.closeRequest = null;
        }
        const writer = state.writer;
        if (writer) {
            if (!writer.waiting) {
                writer.ready = deferred();
                handled(writer.ready.promise);
            }
            writer.waiting = false;
            writer.ready.reject(error);
            writer.closed.reject(error);
        }
    };
    const advanceWritable = (state) => {
        if (!state.started || state.inFlight || state.state !== "writable") return;
        if (state.queue.length === 0) {
            if (state.closeRequest) {
                const request = state.closeRequest;
                state.inFlight = true;
                callPromise(state.sink, "close", []).then(
                    () => {
                        state.inFlight = false;
                        state.state = "closed";
                        state.closeRequest = null;
                        request.resolve(undefined);
                        if (state.writer) state.writer.closed.resolve(undefined);
                    },
                    (error) => {
                        state.inFlight = false;
                        errorWritable(state, error);
                    },
                );
            }
            return;
        }
        const item = state.queue[0];
        state.inFlight = true;
        callPromise(state.sink, "write", [item.chunk, state.controller]).then(
            () => {
                state.inFlight = false;
                state.queue.shift();
                state.queueTotal -= item.size;
                if (state.queue.length === 0) state.queueTotal = 0;
                item.resolve(undefined);
                updateBackpressure(state);
                advanceWritable(state);
            },
            (error) => {
                state.inFlight = false;
                errorWritable(state, error);
            },
        );
    };
    const abortWritable = (state, reason) => {
        if (state.state === "closed" || state.state === "errored") return Promise.resolve(undefined);
        state.abortController.abort(reason);
        errorWritable(state, reason);
        return callPromise(state.sink, "abort", [reason]).then(() => undefined);
    };
    const closeWritable = (state) => {
        if (state.state === "closed" || state.closeRequest) {
            return Promise.reject(new TypeError("Failed to execute 'close': Cannot close a stream that is already closed or closing"));
        }
        if (state.state === "errored") return Promise.reject(state.storedError);
        const request = deferred();
        state.closeRequest = request;
        state.closeRequested = true;
        if (state.writer && state.writer.waiting) {
            state.writer.waiting = false;
            state.writer.ready.resolve(undefined);
        }
        advanceWritable(state);
        return request.promise;
    };

    class WritableStreamDefaultController {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
        }
        get signal() { return writableControllers.get(this).abortController.signal; }
        error(error) { errorWritable(writableControllers.get(this), error); }
    }
    const writableControllers = new WeakMap();

    const writerInternals = new WeakMap();
    const writerOf = (writer) => {
        const entry = writerInternals.get(writer);
        if (!entry) throw new TypeError("Illegal invocation");
        return entry;
    };
    const writerReleased = () => Promise.reject(new TypeError("Writer was released"));
    class WritableStreamDefaultWriter {
        constructor(stream) {
            const state = writables.get(stream);
            if (!state) throw new TypeError("Failed to construct 'WritableStreamDefaultWriter': parameter 1 is not of type 'WritableStream'.");
            if (state.writer) throw new TypeError("Failed to construct 'WritableStreamDefaultWriter': WritableStream is locked");
            const internal = { ready: deferred(), closed: deferred(), waiting: false };
            handled(internal.ready.promise);
            handled(internal.closed.promise);
            state.writer = internal;
            writerInternals.set(this, { state, internal });
            if (state.state === "closed") {
                internal.ready.resolve(undefined);
                internal.closed.resolve(undefined);
            } else if (state.state === "errored") {
                internal.ready.reject(state.storedError);
                internal.closed.reject(state.storedError);
            } else {
                internal.ready.resolve(undefined);
                updateBackpressure(state);
            }
        }
        get closed() { return writerOf(this).internal.closed.promise; }
        get ready() { return writerOf(this).internal.ready.promise; }
        get desiredSize() {
            const { state, internal } = writerOf(this);
            if (state.writer !== internal) throw new TypeError("Writer was released");
            return writableDesiredSize(state);
        }
        write(chunk) {
            const entry = writerInternals.get(this);
            if (!entry || entry.state.writer !== entry.internal) return writerReleased();
            const state = entry.state;
            if (state.state === "errored") return Promise.reject(state.storedError);
            if (state.closeRequested || state.state === "closed") {
                return Promise.reject(new TypeError("Failed to execute 'write': Cannot write to a closing or closed stream"));
            }
            let size;
            try {
                size = state.size(chunk);
                if (!(size >= 0) || size === Infinity) throw new RangeError("Invalid chunk size");
            } catch (error) {
                errorWritable(state, error);
                return Promise.reject(error);
            }
            const request = deferred();
            state.queue.push({ chunk, size, resolve: request.resolve, reject: request.reject });
            state.queueTotal += size;
            updateBackpressure(state);
            advanceWritable(state);
            return request.promise;
        }
        close() {
            const entry = writerInternals.get(this);
            if (!entry || entry.state.writer !== entry.internal) return writerReleased();
            return closeWritable(entry.state);
        }
        abort(reason) {
            const entry = writerInternals.get(this);
            if (!entry || entry.state.writer !== entry.internal) return writerReleased();
            return abortWritable(entry.state, reason);
        }
        releaseLock() {
            const { state, internal } = writerOf(this);
            if (state.writer !== internal) return;
            const error = new TypeError("Writer was released");
            if (!internal.waiting) {
                internal.ready = deferred();
                handled(internal.ready.promise);
            }
            internal.waiting = false;
            internal.ready.reject(error);
            internal.closed.reject(error);
            internal.closed = deferred();
            handled(internal.closed.promise);
            internal.closed.reject(error);
            state.writer = null;
        }
    }

    class WritableStream {
        constructor(sink = undefined, strategy = undefined) {
            const underlying = sink ?? {};
            if (underlying.type !== undefined) throw new RangeError("Failed to construct 'WritableStream': invalid type");
            const { hwm, size } = strategyOf(strategy, 1);
            const controller = new WritableStreamDefaultController(KEY);
            const state = {
                state: "writable",
                queue: [],
                queueTotal: 0,
                hwm,
                size,
                sink: underlying,
                controller,
                abortController: new AbortController(),
                started: false,
                inFlight: false,
                closeRequested: false,
                closeRequest: null,
                storedError: undefined,
                writer: null,
            };
            writables.set(this, state);
            writableControllers.set(controller, state);
            const start = Promise.resolve(typeof underlying.start === "function" ? underlying.start(controller) : undefined);
            start.then(
                () => {
                    state.started = true;
                    advanceWritable(state);
                },
                (error) => errorWritable(state, error),
            );
        }
        get locked() { return writableState(this).writer !== null; }
        abort(reason) {
            const state = writables.get(this);
            if (!state) return Promise.reject(new TypeError("Illegal invocation"));
            if (state.writer) return Promise.reject(new TypeError("Failed to execute 'abort': Cannot abort a locked stream"));
            return abortWritable(state, reason);
        }
        close() {
            const state = writables.get(this);
            if (!state) return Promise.reject(new TypeError("Illegal invocation"));
            if (state.writer) return Promise.reject(new TypeError("Failed to execute 'close': Cannot close a locked stream"));
            return closeWritable(state);
        }
        getWriter() { return new WritableStreamDefaultWriter(this); }
    }

    // --------------------------------------------------------------- transform
    class TransformStreamDefaultController {
        constructor(key) {
            if (key !== KEY) throw new TypeError("Illegal constructor");
        }
        get desiredSize() { return transformControllers.get(this).readable.desiredSize; }
        enqueue(chunk) { transformControllers.get(this).readable.enqueue(chunk); }
        error(reason) {
            const parts = transformControllers.get(this);
            try { parts.readable.error(reason); } catch {}
            parts.writable.error(reason);
        }
        terminate() {
            const parts = transformControllers.get(this);
            try { parts.readable.close(); } catch {}
            parts.writable.error(new TypeError("The transform stream has been terminated"));
        }
    }
    const transformControllers = new WeakMap();

    const transformReadable = new WeakMap();
    const transformWritable = new WeakMap();
    class TransformStream {
        constructor(transformer = undefined, writableStrategy = undefined, readableStrategy = undefined) {
            const t = transformer ?? {};
            if (t.readableType !== undefined || t.writableType !== undefined) throw new RangeError("Failed to construct 'TransformStream': invalid type");
            const controller = new TransformStreamDefaultController(KEY);
            const parts = { readable: null, writable: null };
            transformControllers.set(controller, parts);
            const started = deferred();
            const errorReadableSide = (error) => {
                try { parts.readable.error(error); } catch {}
            };
            const readable = new ReadableStream(
                {
                    start(c) { parts.readable = c; return started.promise; },
                    cancel(reason) {
                        parts.writable.error(reason);
                        return callPromise(t, "cancel", [reason]);
                    },
                },
                readableStrategy ?? { highWaterMark: 0 },
            );
            const writable = new WritableStream(
                {
                    start(c) { parts.writable = c; return started.promise; },
                    write(chunk) {
                        const result = typeof t.transform === "function" ? callPromise(t, "transform", [chunk, controller]) : Promise.resolve(controller.enqueue(chunk));
                        return result.catch((error) => {
                            errorReadableSide(error);
                            throw error;
                        });
                    },
                    close() {
                        return callPromise(t, "flush", [controller]).then(
                            () => { try { parts.readable.close(); } catch {} },
                            (error) => {
                                errorReadableSide(error);
                                throw error;
                            },
                        );
                    },
                    abort(reason) {
                        errorReadableSide(reason);
                        return callPromise(t, "cancel", [reason]);
                    },
                },
                writableStrategy,
            );
            try {
                started.resolve(typeof t.start === "function" ? t.start(controller) : undefined);
            } catch (error) {
                started.reject(error);
            }
            transformReadable.set(this, readable);
            transformWritable.set(this, writable);
        }
        get readable() { return transformReadable.get(this); }
        get writable() { return transformWritable.get(this); }
    }

    // A TransformStream subclass-like base for the platform's own transforms.
    const definePair = (Class, makeTransformer) => {
        const pairs = new WeakMap();
        Object.defineProperty(Class.prototype, "readable", { get() { return pairs.get(this).readable; }, configurable: true });
        Object.defineProperty(Class.prototype, "writable", { get() { return pairs.get(this).writable; }, configurable: true });
        return (instance, ...args) => pairs.set(instance, new TransformStream(makeTransformer(...args)));
    };

    class TextEncoderStream {
        constructor() { initEncoder(this); }
        get encoding() { return "utf-8"; }
    }
    const initEncoder = definePair(TextEncoderStream, () => {
        const encoder = new TextEncoder();
        let pendingHigh = "";
        return {
            transform(chunk, controller) {
                let text = pendingHigh + String(chunk);
                pendingHigh = "";
                const last = text.charCodeAt(text.length - 1);
                if (last >= 0xd800 && last <= 0xdbff) {
                    pendingHigh = text.slice(-1);
                    text = text.slice(0, -1);
                }
                if (text) controller.enqueue(encoder.encode(text));
            },
            flush(controller) {
                if (pendingHigh) controller.enqueue(encoder.encode("�"));
            },
        };
    });

    class TextDecoderStream {
        constructor(label = "utf-8", options = undefined) {
            const decoder = new TextDecoder(label, options);
            decoders.set(this, decoder);
            initDecoder(this, decoder);
        }
        get encoding() { return decoders.get(this).encoding; }
        get fatal() { return decoders.get(this).fatal; }
        get ignoreBOM() { return decoders.get(this).ignoreBOM; }
    }
    const decoders = new WeakMap();
    const initDecoder = definePair(TextDecoderStream, (decoder) => ({
        transform(chunk, controller) {
            const text = decoder.decode(chunk, { stream: true });
            if (text) controller.enqueue(text);
        },
        flush(controller) {
            const text = decoder.decode();
            if (text) controller.enqueue(text);
        },
    }));

    // Compression: the chunks are collected and (de)compressed at the end,
    // in Rust (runtime/compression.rs).
    const formats = ["gzip", "deflate", "deflate-raw"];
    const checkFormat = (name, format) => {
        const value = String(format);
        if (!formats.includes(value)) throw new TypeError(`Failed to construct '${name}': Unsupported compression format: '${value}'`);
        return value;
    };
    const toBytes = (chunk) => {
        if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
        if (ArrayBuffer.isView(chunk)) return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
        throw new TypeError("The provided value is not of type '(ArrayBuffer or ArrayBufferView)'");
    };
    const collector = (run) => () => {
        const parts = [];
        let total = 0;
        return {
            transform(chunk) {
                const bytes = toBytes(chunk);
                parts.push(bytes.slice());
                total += bytes.length;
            },
            flush(controller) {
                const all = new Uint8Array(total);
                let offset = 0;
                for (const part of parts) {
                    all.set(part, offset);
                    offset += part.length;
                }
                const out = new Uint8Array(run(all.buffer));
                if (out.length) controller.enqueue(out);
            },
        };
    };
    class CompressionStream {
        constructor(format) {
            const value = checkFormat("CompressionStream", format);
            initCompression(this, value);
        }
    }
    const initCompression = definePair(CompressionStream, (format) => collector((buffer) => __blitz_compress(format, buffer))());
    class DecompressionStream {
        constructor(format) {
            const value = checkFormat("DecompressionStream", format);
            initDecompression(this, value);
        }
    }
    const initDecompression = definePair(DecompressionStream, (format) => collector((buffer) => __blitz_decompress(format, buffer))());

    if (typeof Blob === "function" && typeof Blob.prototype.stream !== "function") {
        Object.defineProperty(Blob.prototype, "stream", {
            value: function stream() {
                const blob = this;
                return new ReadableStream({
                    type: "bytes",
                    start(controller) {
                        return blob.arrayBuffer().then((buffer) => {
                            if (buffer.byteLength) controller.enqueue(new Uint8Array(buffer));
                            controller.close();
                        });
                    },
                });
            },
            writable: true,
            configurable: true,
        });
    }

    Object.assign(globalThis, {
        ReadableStream,
        ReadableStreamDefaultReader,
        ReadableStreamBYOBReader,
        ReadableStreamDefaultController,
        ReadableByteStreamController,
        WritableStream,
        WritableStreamDefaultWriter,
        WritableStreamDefaultController,
        TransformStream,
        TransformStreamDefaultController,
        CountQueuingStrategy,
        ByteLengthQueuingStrategy,
        TextEncoderStream,
        TextDecoderStream,
        CompressionStream,
        DecompressionStream,
    });
    for (const name of ["ReadableStreamDefaultReader", "ReadableStreamBYOBReader", "WritableStreamDefaultWriter"]) {
        Object.defineProperty(globalThis, name, { enumerable: false });
    }

    // For `network.js` (which removes it): whether a stream was read from.
    Object.defineProperty(globalThis, "__blitz_stream_disturbed", {
        value: (stream) => {
            const state = readables.get(stream);
            return Boolean(state && state.disturbed);
        },
        configurable: true,
    });
})();
