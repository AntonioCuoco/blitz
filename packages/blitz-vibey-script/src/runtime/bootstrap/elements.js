// Element properties and methods that sites use every day: forms, select
// boxes, dialogs, images, media, iframes. All elements share one native
// prototype, so each member checks the element's tag and does what that
// element's interface does (or what a browser that cannot play media or
// draw on a canvas does).
(function () {
    if (!document.documentElement) return;
    const elementProto = Object.getPrototypeOf(document.documentElement);
    const define = (name, descriptor) => {
        Object.defineProperty(elementProto, name, { configurable: true, enumerable: true, ...descriptor });
    };
    const defineIfMissing = (name, descriptor) => {
        if (!Object.prototype.hasOwnProperty.call(elementProto, name)) define(name, descriptor);
    };
    // The element's tag, or "" for objects that only inherit from elements
    // (prototypes of custom element classes): their members must not throw.
    const tag = (el) => {
        try {
            return el.localName;
        } catch (e) {
            return "";
        }
    };
    const is = (el, ...tags) => tags.includes(tag(el));

    // `content`: a <template>'s fragment, otherwise the `content` attribute
    // (<meta content>). It was read-only for every element.
    const templateContent = Object.getOwnPropertyDescriptor(elementProto, "content");
    define("content", {
        get() {
            if (tag(this) === "template" && templateContent && templateContent.get) return templateContent.get.call(this);
            return this.getAttribute("content") ?? "";
        },
        set(value) {
            if (tag(this) !== "template") this.setAttribute("content", String(value));
        },
    });

    // Forms
    const FORM_ASSOCIATED = ["button", "fieldset", "input", "object", "output", "select", "textarea", "img"];
    const LABELABLE = ["button", "input", "meter", "output", "progress", "select", "textarea"];
    const SUBMITTABLE = ["button", "fieldset", "input", "object", "output", "select", "textarea"];
    defineIfMissing("form", {
        get() {
            if (!is(this, ...FORM_ASSOCIATED, "label", "legend", "option")) return undefined;
            const owner = this.getAttribute("form");
            if (owner) {
                const form = document.getElementById(owner);
                return form && tag(form) === "form" ? form : null;
            }
            return this.closest("form");
        },
    });
    defineIfMissing("elements", {
        get() {
            if (!is(this, "form", "fieldset")) return undefined;
            const inside = [...this.querySelectorAll(SUBMITTABLE.join(","))];
            if (tag(this) === "form" && this.id) {
                for (const el of document.querySelectorAll(`[form="${CSS.escape(this.id)}"]`)) if (!inside.includes(el)) inside.push(el);
            }
            for (const el of inside) if (el.name && !(el.name in inside)) inside[el.name] = el;
            inside.namedItem = (name) => inside.find((el) => el.name === name || el.id === name) ?? null;
            return inside;
        },
    });
    defineIfMissing("labels", {
        get() {
            if (!is(this, ...LABELABLE)) return undefined;
            const labels = this.id ? [...document.querySelectorAll(`label[for="${CSS.escape(this.id)}"]`)] : [];
            const wrapping = this.closest("label");
            if (wrapping && !wrapping.hasAttribute("for") && !labels.includes(wrapping)) labels.push(wrapping);
            return labels;
        },
    });
    defineIfMissing("control", {
        get() {
            if (tag(this) !== "label") return undefined;
            const id = this.getAttribute("for");
            if (id !== null) {
                const el = document.getElementById(id);
                return el && is(el, ...LABELABLE) ? el : null;
            }
            return this.querySelector(LABELABLE.join(",")) ?? null;
        },
    });
    // Constraint validation: `required`, `pattern`, `min`/`max`, lengths, plus setCustomValidity.
    const customMessages = new WeakMap();
    const validityOf = (el) => {
        const value = el.value ?? "";
        const type = (el.getAttribute("type") || "text").toLowerCase();
        const custom = customMessages.get(el) || "";
        const checkable = type === "checkbox" || type === "radio";
        const valueMissing = el.hasAttribute("required") && !el.disabled && (checkable ? !el.checked : value === "");
        let patternMismatch = false;
        const pattern = el.getAttribute("pattern");
        if (pattern && value !== "") {
            try { patternMismatch = !new RegExp(`^(?:${pattern})$`, "v").test(value); } catch (e) {}
        }
        const typeMismatch = value !== "" && ((type === "email" && !/^[^\s@]+@[^\s@]+$/.test(value)) || (type === "url" && !/^[a-z][a-z0-9+.-]*:/i.test(value)));
        const number = Number(value);
        const numeric = value !== "" && ["number", "range"].includes(type);
        const rangeUnderflow = numeric && el.hasAttribute("min") && number < Number(el.getAttribute("min"));
        const rangeOverflow = numeric && el.hasAttribute("max") && number > Number(el.getAttribute("max"));
        const max = Number(el.getAttribute("maxlength") ?? -1);
        const min = Number(el.getAttribute("minlength") ?? -1);
        const tooLong = max >= 0 && value.length > max;
        const tooShort = min >= 0 && value !== "" && value.length < min;
        const flags = { valueMissing, typeMismatch, patternMismatch, tooLong, tooShort, rangeUnderflow, rangeOverflow, stepMismatch: false, badInput: false, customError: custom !== "" };
        return { ...flags, valid: !Object.values(flags).some(Boolean) };
    };
    const validatable = (el) => is(el, "input", "select", "textarea", "button", "output", "fieldset", "object");
    defineIfMissing("validity", { get() { return validatable(this) ? Object.freeze(validityOf(this)) : undefined; } });
    defineIfMissing("willValidate", { get() { return validatable(this) && !this.disabled && !is(this, "fieldset", "output", "object"); } });
    defineIfMissing("validationMessage", {
        get() {
            if (!validatable(this)) return undefined;
            const v = validityOf(this);
            if (v.valid) return "";
            return customMessages.get(this) || (v.valueMissing ? "Compila questo campo." : "Il valore non è valido.");
        },
    });
    defineIfMissing("setCustomValidity", { value(message) { customMessages.set(this, String(message)); }, writable: true });
    const check = function () {
        if (tag(this) === "form") {
            return [...this.querySelectorAll("input,select,textarea")].every((el) => validityOf(el).valid);
        }
        const valid = validityOf(this).valid;
        if (!valid) this.dispatchEvent(new Event("invalid", { cancelable: true }));
        return valid;
    };
    defineIfMissing("checkValidity", { value: check, writable: true });
    defineIfMissing("reportValidity", { value: check, writable: true });
    defineIfMissing("reset", {
        value() {
            if (tag(this) !== "form") return;
            if (!this.dispatchEvent(new Event("reset", { bubbles: true, cancelable: true }))) return;
            for (const el of this.querySelectorAll("input,textarea,select")) {
                if (tag(el) === "textarea") el.value = el.textContent;
                else if (tag(el) === "select") el.selectedIndex = [...el.querySelectorAll("option")].findIndex((o) => o.hasAttribute("selected"));
                else if (["checkbox", "radio"].includes((el.getAttribute("type") || "").toLowerCase())) el.checked = el.hasAttribute("checked");
                else el.value = el.getAttribute("value") ?? "";
            }
        },
        writable: true,
    });
    defineIfMissing("valueAsNumber", {
        get() { return tag(this) === "input" ? (this.value === "" ? NaN : Number(this.value)) : undefined; },
        set(v) { if (tag(this) === "input") this.value = Number.isNaN(v) ? "" : String(v); },
    });
    defineIfMissing("files", { get() { return tag(this) === "input" && (this.getAttribute("type") || "").toLowerCase() === "file" ? [] : null; } });

    // <select> and <option>
    defineIfMissing("options", {
        get() {
            if (!is(this, "select", "datalist")) return undefined;
            const options = [...this.querySelectorAll("option")];
            options.add = (option, before) => this.insertBefore(option, typeof before === "number" ? options[before] ?? null : before ?? null);
            options.remove = (index) => options[index] && options[index].remove();
            return options;
        },
    });
    defineIfMissing("selectedIndex", {
        get() {
            if (tag(this) !== "select") return undefined;
            const options = [...this.querySelectorAll("option")];
            const selected = options.findIndex((o) => o.selected);
            return selected >= 0 ? selected : (options.length && !this.multiple ? 0 : -1);
        },
        set(index) {
            if (tag(this) !== "select") return;
            [...this.querySelectorAll("option")].forEach((o, i) => { o.selected = i === Number(index); });
        },
    });
    defineIfMissing("selectedOptions", { get() { return tag(this) === "select" ? [...this.querySelectorAll("option")].filter((o) => o.selected) : undefined; } });
    defineIfMissing("text", {
        get() { return tag(this) === "option" ? this.textContent.replace(/\s+/g, " ").trim() : tag(this) === "a" || tag(this) === "title" || tag(this) === "script" ? this.textContent : undefined; },
        set(value) { if (is(this, "option", "a", "title", "script")) this.textContent = String(value); },
    });
    defineIfMissing("index", {
        get() {
            if (tag(this) !== "option") return undefined;
            const select = this.closest("select");
            return select ? [...select.querySelectorAll("option")].indexOf(this) : 0;
        },
    });

    // <dialog>
    defineIfMissing("returnValue", { get() { return tag(this) === "dialog" ? this.__returnValue ?? "" : undefined; }, set(v) { this.__returnValue = String(v); } });
    for (const name of ["show", "showModal"]) {
        defineIfMissing(name, {
            value() {
                if (tag(this) !== "dialog") throw new TypeError(`${name} is not a function`);
                if (name === "showModal") compatUse("dialog.showModal");
                this.setAttribute("open", "");
            },
            writable: true,
        });
    }
    // `close` exists on other objects (e.g. window.close): only add it for elements.
    defineIfMissing("close", {
        value(returnValue) {
            if (tag(this) !== "dialog") return;
            if (!this.hasAttribute("open")) return;
            if (returnValue !== undefined) this.returnValue = returnValue;
            this.removeAttribute("open");
            this.dispatchEvent(new Event("close"));
        },
        writable: true,
    });

    // <img>: the intrinsic size is not exposed by the engine; use the
    // attributes, then the laid-out size.
    defineIfMissing("naturalWidth", { get() { return tag(this) === "img" ? Number(this.getAttribute("width")) || this.getBoundingClientRect().width || 0 : undefined; } });
    defineIfMissing("naturalHeight", { get() { return tag(this) === "img" ? Number(this.getAttribute("height")) || this.getBoundingClientRect().height || 0 : undefined; } });
    defineIfMissing("complete", { get() { return tag(this) === "img" ? true : undefined; } });
    defineIfMissing("currentSrc", { get() { return is(this, "img", "video", "audio") ? this.src ?? "" : undefined; } });
    defineIfMissing("decode", { value() { return Promise.resolve(); }, writable: true });

    // <canvas>: no drawing in Blitz yet; browsers return null for a context
    // they cannot create.
    defineIfMissing("getContext", { value() { return null; }, writable: true });
    defineIfMissing("toDataURL", { value() { return "data:,"; }, writable: true });
    defineIfMissing("toBlob", { value(callback) { setTimeout(() => callback(null)); }, writable: true });

    // <video>/<audio>: no playback in Blitz yet; they behave like media with
    // no supported source.
    const media = (el) => is(el, "video", "audio");
    const mediaValues = {
        paused: true, ended: false, seeking: false, currentTime: 0, duration: NaN, volume: 1, playbackRate: 1,
        defaultPlaybackRate: 1, readyState: 0, networkState: 3, videoWidth: 0, videoHeight: 0, error: null,
    };
    for (const [name, value] of Object.entries(mediaValues)) {
        defineIfMissing(name, {
            get() { return media(this) ? (this.__media && name in this.__media ? this.__media[name] : value) : undefined; },
            set(v) { if (media(this)) (this.__media ??= {})[name] = v; },
        });
    }
    const emptyRanges = () => ({ length: 0, start() { throw new DOMException("Index out of range", "IndexSizeError"); }, end() { throw new DOMException("Index out of range", "IndexSizeError"); } });
    for (const name of ["buffered", "played", "seekable"]) defineIfMissing(name, { get() { return media(this) ? emptyRanges() : undefined; } });
    defineIfMissing("play", { value() { compatUse("HTMLMediaElement"); return Promise.reject(new DOMException("The element has no supported sources.", "NotSupportedError")); }, writable: true });
    defineIfMissing("pause", { value() {}, writable: true });
    defineIfMissing("load", { value() { if (media(this)) compatUse("HTMLMediaElement"); }, writable: true });
    defineIfMissing("canPlayType", { value() { compatUse("HTMLMediaElement"); return ""; }, writable: true });

    // <iframe>: the engine does not expose the frame's window yet.
    const frameWindow = (el) => {
        if (!is(el, "iframe", "frame", "object")) return undefined;
        compatUse("iframe.contentWindow");
        return null;
    };
    defineIfMissing("contentWindow", { get() { return frameWindow(this); } });
    defineIfMissing("contentDocument", { get() { return frameWindow(this); } });
})();
