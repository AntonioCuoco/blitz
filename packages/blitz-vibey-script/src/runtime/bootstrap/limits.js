// Limits that keep hostile or broken pages from aborting the process (see
// limits.rs). JSON.parse and JSON.stringify recurse natively in Boa: refuse
// first what is nested too deeply, with the errors browsers throw. The length
// of strings is limited by Boa itself (vendor/boa_engine/src/string_limit.rs).
(function () {
    const MAX_NESTING = 1000;

    const parse = JSON.parse;
    Object.defineProperty(JSON, "parse", {
        value: function parse_(text, reviver) {
            if (typeof text === "string" && text.length > MAX_NESTING && __blitz_json_depth(text) > MAX_NESTING) {
                throw new SyntaxError("JSON.parse: input nested more than " + MAX_NESTING + " levels deep");
            }
            return parse.call(this, text, reviver);
        },
        writable: true,
        configurable: true,
    });

    // Plain objects and arrays only: other objects may have getters with side effects.
    const plain = (v) => Array.isArray(v) || Object.getPrototypeOf(v) === Object.prototype || Object.getPrototypeOf(v) === null;
    const tooDeep = (value) => {
        const stack = [value, 0];
        const seen = new Set();
        let visited = 0;
        while (stack.length) {
            const depth = stack.pop();
            const v = stack.pop();
            if (v === null || typeof v !== "object" || !plain(v) || seen.has(v)) continue;
            if (depth > MAX_NESTING) return true;
            // Cycles are left to JSON.stringify, which reports them.
            seen.add(v);
            if (++visited > 200000) return false;
            const keys = Array.isArray(v) ? v.keys() : Object.keys(v);
            for (const k of keys) stack.push(v[k], depth + 1);
        }
        return false;
    };
    const stringify = JSON.stringify;
    Object.defineProperty(JSON, "stringify", {
        value: function stringify_(value, replacer, space) {
            if (value !== null && typeof value === "object" && tooDeep(value)) {
                throw new RangeError("JSON.stringify: value nested more than " + MAX_NESTING + " levels deep");
            }
            return stringify.call(this, value, replacer, space);
        },
        writable: true,
        configurable: true,
    });
})();
