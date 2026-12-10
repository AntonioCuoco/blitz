// `WebAssembly`: the JavaScript API over runtime/wasm.rs (wasmi).
// Module, Instance, Memory, Table, Global, validate/compile/instantiate and
// their streaming forms, CompileError/LinkError/RuntimeError. Not done: Tag
// and Exception (the exception-handling proposal), shared memories.
(function () {
    if (typeof globalThis.WebAssembly !== "undefined" || typeof __blitz_wasm_compile !== "function") return;

    const errorClass = (name) => {
        const Class = class extends Error {
            constructor(message) {
                super(message);
                this.name = name;
            }
        };
        Object.defineProperty(Class, "name", { value: name });
        return Class;
    };
    const CompileError = errorClass("CompileError");
    const LinkError = errorClass("LinkError");
    const RuntimeError = errorClass("RuntimeError");
    // Native errors arrive as "__wasm_<kind>__:<message>".
    const translate = (error) => {
        const match = error && typeof error.message === "string" && /^__wasm_(compile|link|runtime)__:([\s\S]*)$/.exec(error.message);
        if (!match) return error;
        const Class = { compile: CompileError, link: LinkError, runtime: RuntimeError }[match[1]];
        return new Class(match[2]);
    };
    const guarded = (fn) => {
        try {
            return fn();
        } catch (error) {
            throw translate(error);
        }
    };
    const toBuffer = (source, what) => {
        if (source instanceof ArrayBuffer) return source.slice(0);
        if (ArrayBuffer.isView(source)) return source.buffer.slice(source.byteOffset, source.byteOffset + source.byteLength);
        throw new TypeError(`WebAssembly.${what}(): Argument 0 must be a buffer source`);
    };

    // Exported functions: one JS function per handle.
    const funcs = new Map();
    Object.defineProperty(globalThis, "__blitz_wasm_func", {
        value(handle) {
            let fn = funcs.get(handle);
            if (fn) return fn;
            const arity = __blitz_wasm_func_arity(handle);
            fn = {
                [String(handle)](...args) {
                    return guarded(() => __blitz_wasm_call(handle, args));
                },
            }[String(handle)];
            Object.defineProperty(fn, "length", { value: arity });
            Object.defineProperty(fn, "__blitzWasmHandle", { value: handle });
            funcs.set(handle, fn);
            return fn;
        },
        configurable: true,
    });

    const handleOf = new WeakMap(); // Memory/Table/Global -> { kind, handle }
    Object.defineProperty(globalThis, "__blitz_wasm_object_handle", {
        value(object, kind) {
            const entry = handleOf.get(object);
            return entry && entry.kind === kind ? entry.handle : undefined;
        },
        configurable: true,
    });
    const wrap = (Class, kind, handle) => {
        const object = Object.create(Class.prototype);
        handleOf.set(object, { kind, handle });
        return object;
    };
    const own = (object, kind, method) => {
        const entry = handleOf.get(object);
        if (!entry || entry.kind !== kind) throw new TypeError(`WebAssembly.${kind[0].toUpperCase() + kind.slice(1)}.${method}(): Receiver is not a WebAssembly.${kind}`);
        return entry.handle;
    };

    const moduleHandle = new WeakMap();
    class Module {
        constructor(bytes) {
            if (!new.target) throw new TypeError("WebAssembly.Module must be invoked with 'new'");
            moduleHandle.set(this, guarded(() => __blitz_wasm_compile(toBuffer(bytes, "Module"))));
        }
        static imports(module) {
            return __blitz_wasm_module_imports(moduleOf(module)).map(([module, name, kind]) => ({ module, name, kind }));
        }
        static exports(module) {
            return __blitz_wasm_module_exports(moduleOf(module)).map(([name, kind]) => ({ name, kind }));
        }
        static customSections(module, name) {
            return __blitz_wasm_custom_sections(moduleOf(module), String(name));
        }
    }
    const moduleOf = (module) => {
        const handle = moduleHandle.get(module);
        if (handle === undefined) throw new TypeError("WebAssembly.Module: Argument 0 must be a WebAssembly.Module");
        return handle;
    };

    class Instance {
        constructor(module, importObject = undefined) {
            if (!new.target) throw new TypeError("WebAssembly.Instance must be invoked with 'new'");
            const handle = moduleOf(module);
            const imports = __blitz_wasm_module_imports(handle);
            if (imports.length && (importObject === undefined || importObject === null || typeof importObject !== "object")) {
                throw new TypeError("WebAssembly.Instance(): Imports argument must be present and must be an object");
            }
            const provided = imports.map(([moduleName, name, kind]) => {
                const ns = importObject[moduleName];
                if (ns === undefined || ns === null || (typeof ns !== "object" && typeof ns !== "function")) {
                    throw new TypeError(`WebAssembly.Instance(): Import #0 "${moduleName}": module is not an object or function`);
                }
                const value = ns[name];
                if (kind === "function" && typeof value !== "function") throw new LinkError(`WebAssembly.Instance(): Import "${moduleName}" "${name}": function import requires a callable`);
                return [moduleName, name, value];
            });
            const exports = Object.create(null);
            for (const [name, kind, value] of guarded(() => __blitz_wasm_instantiate(handle, provided))) {
                if (kind === "function") exports[name] = value;
                else if (kind === "memory") exports[name] = wrap(Memory, "memory", value);
                else if (kind === "table") exports[name] = wrap(Table, "table", value);
                else exports[name] = wrap(Global, "global", value);
            }
            Object.defineProperty(this, "exports", { value: Object.freeze(exports), enumerable: true });
        }
    }

    class Memory {
        constructor(descriptor) {
            if (!new.target) throw new TypeError("WebAssembly.Memory must be invoked with 'new'");
            const initial = Number(descriptor?.initial ?? descriptor?.minimum);
            if (!Number.isInteger(initial) || initial < 0 || initial > 65536) throw new TypeError("WebAssembly.Memory(): Property 'initial' is required and must be a valid page count");
            const maximum = descriptor?.maximum === undefined ? -1 : Number(descriptor.maximum);
            if (maximum !== -1 && (!Number.isInteger(maximum) || maximum < initial)) throw new RangeError("WebAssembly.Memory(): Property 'maximum': value is below 'initial'");
            handleOf.set(this, { kind: "memory", handle: __blitz_wasm_memory_new(initial, maximum) });
        }
        get buffer() { return __blitz_wasm_memory_buffer(own(this, "memory", "buffer")); }
        grow(delta) {
            const pages = Number(delta);
            if (!Number.isInteger(pages) || pages < 0) throw new TypeError("WebAssembly.Memory.grow(): Argument 0 must be non-negative");
            return __blitz_wasm_memory_grow(own(this, "memory", "grow"), pages);
        }
    }

    class Table {
        constructor(descriptor, value = undefined) {
            if (!new.target) throw new TypeError("WebAssembly.Table must be invoked with 'new'");
            const element = String(descriptor?.element);
            if (!["anyfunc", "funcref", "externref"].includes(element)) throw new TypeError("WebAssembly.Table(): Descriptor property 'element' must be a WebAssembly reference type");
            const initial = Number(descriptor?.initial ?? descriptor?.minimum);
            if (!Number.isInteger(initial) || initial < 0) throw new TypeError("WebAssembly.Table(): Property 'initial' is required");
            const maximum = descriptor?.maximum === undefined ? -1 : Number(descriptor.maximum);
            const init = value === undefined ? null : value;
            handleOf.set(this, { kind: "table", handle: __blitz_wasm_table_new(element, initial, maximum, init) });
        }
        get length() { return __blitz_wasm_table_info(own(this, "table", "length"))[0]; }
        get(index) { return __blitz_wasm_table_get(own(this, "table", "get"), Number(index)); }
        set(index, value = null) { __blitz_wasm_table_set(own(this, "table", "set"), Number(index), value); }
        grow(delta, value = null) { return __blitz_wasm_table_grow(own(this, "table", "grow"), Number(delta), value); }
    }

    class Global {
        constructor(descriptor, value = undefined) {
            if (!new.target) throw new TypeError("WebAssembly.Global must be invoked with 'new'");
            const type = String(descriptor?.value);
            if (!["i32", "i64", "f32", "f64", "anyfunc", "funcref", "externref"].includes(type)) throw new TypeError("WebAssembly.Global(): Descriptor property 'value' must be a WebAssembly type");
            handleOf.set(this, { kind: "global", handle: __blitz_wasm_global_new(type, Boolean(descriptor?.mutable), value) });
        }
        get value() { return __blitz_wasm_global_get(own(this, "global", "value")); }
        set value(v) { __blitz_wasm_global_set(own(this, "global", "value"), v); }
        valueOf() { return this.value; }
    }

    const asPromise = (fn) => {
        try {
            return Promise.resolve(fn());
        } catch (error) {
            return Promise.reject(error);
        }
    };
    const fromResponse = (source) =>
        Promise.resolve(source).then((response) => {
            if (!(response instanceof Response)) throw new TypeError("WebAssembly: Argument 0 must be provided and must be a Response");
            if (!response.ok) throw new TypeError(`WebAssembly: HTTP status code is not ok (${response.status})`);
            return response.arrayBuffer();
        });
    const WebAssembly = {
        Module,
        Instance,
        Memory,
        Table,
        Global,
        CompileError,
        LinkError,
        RuntimeError,
        validate(bytes) { return __blitz_wasm_validate(toBuffer(bytes, "validate")); },
        compile(bytes) { return asPromise(() => new Module(bytes)); },
        instantiate(source, importObject = undefined) {
            if (source instanceof Module) return asPromise(() => new Instance(source, importObject));
            return asPromise(() => {
                const module = new Module(source);
                return { module, instance: new Instance(module, importObject) };
            });
        },
        compileStreaming(source) { return fromResponse(source).then((bytes) => new Module(bytes)); },
        instantiateStreaming(source, importObject = undefined) {
            return fromResponse(source).then((bytes) => {
                const module = new Module(bytes);
                return { module, instance: new Instance(module, importObject) };
            });
        },
    };
    Object.defineProperty(WebAssembly, Symbol.toStringTag, { value: "WebAssembly" });
    for (const Class of [Module, Instance, Memory, Table, Global]) {
        Object.defineProperty(Class.prototype, Symbol.toStringTag, { value: `WebAssembly.${Class.name}`, configurable: true });
    }
    Object.defineProperty(globalThis, "WebAssembly", { value: WebAssembly, writable: true, configurable: true });
})();
