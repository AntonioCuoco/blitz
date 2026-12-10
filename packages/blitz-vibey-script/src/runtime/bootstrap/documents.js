// Inert documents and assorted document-level APIs sites rely on.
(function () {
    const documentProto = Object.getPrototypeOf(document);

    // `document.title` is writable: setting it rewrites (or creates) <title>.
    // SPA routers set it on every page change.
    const title = Object.getOwnPropertyDescriptor(documentProto, "title");
    if (title && !title.set) {
        Object.defineProperty(documentProto, "title", {
            get: title.get,
            set(value) {
                let element = this.querySelector("title");
                if (!element) {
                    const head = this.head || this.documentElement;
                    if (!head) return;
                    element = this.createElement("title");
                    head.appendChild(element);
                }
                element.textContent = String(value);
            },
            configurable: true,
        });
    }

    // An inert HTML document: a detached <html><head><body> whose scripts never
    // run, for `document.implementation.createHTMLDocument` and `DOMParser`.
    // jQuery calls createHTMLDocument while it starts, to parse HTML safely.
    // It is a separate tree in the same Blitz document, so element-creating
    // methods delegate to the real document.
    const inertDocument = (titleText) => {
        const html = document.createElement("html");
        const head = document.createElement("head");
        const body = document.createElement("body");
        html.append(head, body);
        if (titleText !== undefined) {
            const t = document.createElement("title");
            t.textContent = String(titleText);
            head.append(t);
        }
        const doc = {
            nodeType: 9,
            nodeName: "#document",
            documentElement: html,
            head,
            body,
            URL: "about:blank",
            baseURI: document.baseURI,
            readyState: "complete",
            contentType: "text/html",
            compatMode: "CSS1Compat",
            characterSet: "UTF-8",
            defaultView: null,
            get title() {
                const t = head.querySelector("title");
                return t ? t.textContent : "";
            },
            get childNodes() {
                return [html];
            },
            get children() {
                return [html];
            },
            get firstChild() {
                return html;
            },
            get firstElementChild() {
                return html;
            },
            createElement: (name, options) => document.createElement(name, options),
            createElementNS: (ns, name) => document.createElementNS(ns, name),
            createTextNode: (text) => document.createTextNode(text),
            createComment: (text) => document.createComment(text),
            createDocumentFragment: () => document.createDocumentFragment(),
            importNode: (node, deep) => node.cloneNode(deep),
            adoptNode: (node) => node,
            querySelector: (s) => html.querySelector(s),
            querySelectorAll: (s) => html.querySelectorAll(s),
            getElementById: (id) => html.querySelector("#" + CSS.escape(id)),
            getElementsByTagName: (t) => html.getElementsByTagName(t),
            getElementsByClassName: (c) => html.getElementsByClassName(c),
            implementation: null,
            addEventListener() {},
            removeEventListener() {},
        };
        doc.implementation = implementation;
        return doc;
    };
    const implementation = {
        createHTMLDocument: (titleText) => inertDocument(titleText),
        createDocument: () => inertDocument(),
        createDocumentType: (name, publicId, systemId) => ({ nodeType: 10, name, publicId, systemId }),
        hasFeature: () => true,
    };
    if (!document.implementation || typeof document.implementation.createHTMLDocument !== "function") {
        Object.defineProperty(documentProto, "implementation", { get: () => implementation, configurable: true });
    }

    if (typeof globalThis.DOMParser === "undefined") {
        globalThis.DOMParser = class DOMParser {
            parseFromString(text, type) {
                const doc = inertDocument();
                const markup = String(text);
                // Split a full document into head and body; innerHTML never runs scripts.
                const headMatch = /<head[^>]*>([\s\S]*?)<\/head>/i.exec(markup);
                const bodyMatch = /<body[^>]*>([\s\S]*?)<\/body>/i.exec(markup);
                if (headMatch) doc.head.innerHTML = headMatch[1];
                doc.body.innerHTML = bodyMatch ? bodyMatch[1] : headMatch ? "" : markup;
                if (type && !/html/i.test(type)) doc.contentType = type;
                return doc;
            }
        };
    }

    if (typeof globalThis.FileList === "undefined") {
        globalThis.FileList = class FileList {
            constructor() {
                throw new TypeError("Illegal constructor");
            }
        };
    }

    // Constructable stylesheets: `new CSSStyleSheet()`, `replace`/`replaceSync`
    // and `adoptedStyleSheets` (Lit, Shoelace, GitHub's components). Each
    // constructed sheet is backed by a real `<style>`, switched off
    // (`sheet.disabled`), so its rules are parsed by Stylo (an invalid selector
    // throws, as in browsers); adopting it switches it on.
    if (typeof CSSStyleSheet === "function" && typeof __blitz_sheet_for_node === "function") {
        const NativeSheet = CSSStyleSheet;
        const owners = new WeakMap();
        const ConstructedSheet = function CSSStyleSheet(options = {}) {
            if (!new.target) throw new TypeError("Failed to construct 'CSSStyleSheet': Please use the 'new' operator");
            const style = document.createElement("style");
            style.setAttribute("data-blitz-constructed", "");
            style.textContent = " ";
            (document.head || document.documentElement).appendChild(style);
            const sheet = __blitz_sheet_for_node(style);
            if (!sheet) throw new TypeError("Failed to construct 'CSSStyleSheet'");
            // Switched off until adopted.
            sheet.disabled = true;
            owners.set(sheet, { style, disabled: Boolean(options && options.disabled) });
            return sheet;
        };
        ConstructedSheet.prototype = NativeSheet.prototype;
        Object.setPrototypeOf(ConstructedSheet, Object.getPrototypeOf(NativeSheet));
        const ownerOf = (sheet) => {
            const owner = owners.get(sheet);
            if (!owner) throw new DOMException("Can't modify a stylesheet that was not constructed.", "NotAllowedError");
            return owner;
        };
        Object.defineProperty(NativeSheet.prototype, "replaceSync", {
            value(text) { ownerOf(this).style.textContent = String(text); },
            writable: true, configurable: true,
        });
        Object.defineProperty(NativeSheet.prototype, "replace", {
            value(text) {
                try { this.replaceSync(text); return Promise.resolve(this); } catch (e) { return Promise.reject(e); }
            },
            writable: true, configurable: true,
        });
        globalThis.CSSStyleSheet = ConstructedSheet;

        const textOf = (sheet) => [...sheet.cssRules].map((rule) => rule.cssText).join(" ");
        const checkSheets = (value) => {
            const list = [...value];
            for (const sheet of list) ownerOf(sheet);
            return list;
        };
        // On the document: switch the backing <style> elements on and off.
        let adopted = [];
        Object.defineProperty(documentProto, "adoptedStyleSheets", {
            get() { return adopted; },
            set(value) {
                const list = checkSheets(value);
                for (const sheet of adopted) if (!list.includes(sheet)) sheet.disabled = true;
                // The backing <style> elements are not moved: moving one makes
                // Blitz rebuild its sheet from the text and lose `insertRule`
                // changes. Constructed sheets are already after the page's own.
                for (const sheet of list) sheet.disabled = ownerOf(sheet).disabled;
                adopted = list;
            },
            configurable: true,
        });
        // In a shadow root (an element in this engine): a copy of the rules,
        // in a <style> inside it, where the shadow-root scoping applies.
        if (typeof ShadowRoot === "function") {
            const shadowAdopted = new WeakMap();
            Object.defineProperty(ShadowRoot.prototype, "adoptedStyleSheets", {
                get() { return shadowAdopted.get(this) ?? []; },
                set(value) {
                    const list = checkSheets(value);
                    for (const old of this.querySelectorAll(":scope > style[data-blitz-adopted]")) old.remove();
                    for (const sheet of list) {
                        const copy = document.createElement("style");
                        copy.setAttribute("data-blitz-adopted", "");
                        copy.textContent = textOf(sheet);
                        this.prepend(copy);
                    }
                    shadowAdopted.set(this, list);
                },
                configurable: true,
            });
        }
    }

    // `<meta http-equiv="refresh" content="5; URL=...">`: reload or go to the
    // URL after the delay (bot-check pages and old redirects use it).
    const followMetaRefresh = () => {
        const meta = [...document.querySelectorAll("meta[http-equiv]")].find(
            (m) => m.getAttribute("http-equiv").toLowerCase() === "refresh" && !m.closest("noscript"),
        );
        if (!meta) return;
        const match = /^\s*(\d+(?:\.\d+)?)?\s*(?:[;,]\s*(?:url\s*=\s*)?['"]?([^'"]*)['"]?)?\s*$/i.exec(meta.getAttribute("content") || "");
        if (!match) return;
        const delay = Math.min(parseFloat(match[1] || "0"), 3600) * 1000;
        const target = match[2] && match[2].trim();
        setTimeout(() => {
            if (target) location.href = new URL(target, document.baseURI).href;
            else location.reload();
        }, delay);
    };
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", followMetaRefresh);
    else followMetaRefresh();
})();
