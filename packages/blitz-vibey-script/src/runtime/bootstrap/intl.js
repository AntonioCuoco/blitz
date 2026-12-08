    // `Intl` is Boa's implementation (with bundled ICU4X data). This fills its
    // gaps, approximately:
    // - `NumberFormat`: the `currency`, `percent` and `unit` styles (symbols
    //   and units from a small English table) and `formatToParts`
    // - `DateTimeFormat`: the local time zone by default (Boa uses UTC),
    //   `formatToParts` and `timeZoneName`
    // - `toLocaleString` of numbers and dates, through the above
    // - `RelativeTimeFormat` (English and Italian), `DisplayNames` (codes
    //   only) and word segmentation in `Segmenter`
    if (typeof Intl === "object" && typeof Intl.NumberFormat === "function") {
        const NativeNumberFormat = Intl.NumberFormat;
        const NativeDateTimeFormat = Intl.DateTimeFormat;
        const NBSP = " ";
        const defineFormatGetter = (Class, name, state) => {
            Object.defineProperty(Class.prototype, name, {
                configurable: true,
                get() {
                    const bound = state(this)[name + "Bound"];
                    return bound;
                },
            });
        };
        const optionsObject = (options) => (options === undefined ? {} : Object(options));

        // ---- NumberFormat
        const currencyDigits = {
            BHD: 3, BIF: 0, CLP: 0, DJF: 0, GNF: 0, IQD: 3, ISK: 0, JOD: 3, JPY: 0, KMF: 0, KRW: 0,
            KWD: 3, LYD: 3, OMR: 3, PYG: 0, RWF: 0, TND: 3, UGX: 0, VND: 0, VUV: 0, XAF: 0, XOF: 0, XPF: 0,
        };
        const currencySymbols = {
            USD: "$", EUR: "€", GBP: "£", JPY: "¥", CNY: "CN¥", INR: "₹", KRW: "₩", BRL: "R$",
            CAD: "CA$", AUD: "A$", MXN: "MX$", NZD: "NZ$", HKD: "HK$", TWD: "NT$", ILS: "₪",
            VND: "₫", PHP: "₱", XAF: "FCFA", XOF: "F CFA",
        };
        const narrowSymbols = {
            CAD: "$", AUD: "$", MXN: "$", NZD: "$", HKD: "$", TWD: "$", CNY: "¥", RUB: "₽",
            TRY: "₺", UAH: "₴", PLN: "zł", SEK: "kr", NOK: "kr", DKK: "kr", CHF: "CHF", ZAR: "R",
            THB: "฿", NGN: "₦", KZT: "₸",
        };
        const currencyNames = {
            USD: ["US dollar", "US dollars"], EUR: ["euro", "euros"], GBP: ["British pound", "British pounds"],
            JPY: ["Japanese yen", "Japanese yen"], CHF: ["Swiss franc", "Swiss francs"],
            CNY: ["Chinese yuan", "Chinese yuan"], CAD: ["Canadian dollar", "Canadian dollars"],
            AUD: ["Australian dollar", "Australian dollars"], INR: ["Indian rupee", "Indian rupees"],
        };
        const units = {
            kilometer: ["km", "kilometer"], meter: ["m", "meter"], centimeter: ["cm", "centimeter"],
            millimeter: ["mm", "millimeter"], mile: ["mi", "mile"], foot: ["ft", "foot", "feet"],
            inch: ["in", "inch", "inches"], yard: ["yd", "yard"], kilogram: ["kg", "kilogram"],
            gram: ["g", "gram"], pound: ["lb", "pound"], ounce: ["oz", "ounce"], stone: ["st", "stone"],
            liter: ["L", "liter"], milliliter: ["mL", "milliliter"], gallon: ["gal", "gallon"],
            "fluid-ounce": ["fl oz", "fluid ounce"], celsius: ["°C", "degree Celsius", "degrees Celsius"],
            fahrenheit: ["°F", "degree Fahrenheit", "degrees Fahrenheit"], degree: ["deg", "degree"],
            percent: ["%", "percent", "percent"], millisecond: ["ms", "millisecond"],
            second: ["sec", "second"], minute: ["min", "minute"], hour: ["hr", "hour"],
            day: ["day", "day"], week: ["wk", "week"], month: ["mth", "month"], year: ["yr", "year"],
            bit: ["bit", "bit"], byte: ["byte", "byte"], kilobyte: ["kB", "kilobyte"],
            megabyte: ["MB", "megabyte"], gigabyte: ["GB", "gigabyte"], terabyte: ["TB", "terabyte"],
            petabyte: ["PB", "petabyte"], kilobit: ["kb", "kilobit"], megabit: ["Mb", "megabit"],
            gigabit: ["Gb", "gigabit"], acre: ["ac", "acre"], hectare: ["ha", "hectare"],
            "kilometer-per-hour": ["km/h", "kilometer per hour", "kilometers per hour"],
            "mile-per-hour": ["mph", "mile per hour", "miles per hour"],
            "meter-per-second": ["m/s", "meter per second", "meters per second"],
            "liter-per-kilometer": ["L/km", "liter per kilometer", "liters per kilometer"],
            "mile-per-gallon": ["mpg", "mile per gallon", "miles per gallon"],
        };
        // Locales which put a space before `%`
        const spacedPercent = new Set(["de", "fr", "es", "sv", "nb", "no", "fi", "da", "cs", "sk", "pl", "ru", "uk", "nl", "pt-PT", "ca"]);
        const language = (locale) => String(locale).split("-")[0].toLowerCase();
        const digitOptions = [
            "minimumIntegerDigits", "minimumFractionDigits", "maximumFractionDigits",
            "minimumSignificantDigits", "maximumSignificantDigits", "useGrouping", "notation",
            "compactDisplay", "signDisplay", "roundingMode", "roundingPriority", "roundingIncrement",
            "trailingZeroDisplay", "numberingSystem", "localeMatcher",
        ];
        const numberStates = new WeakMap();
        const numberState = (object) => {
            const state = numberStates.get(object);
            if (!state) throw new TypeError("Method called on incompatible receiver");
            return state;
        };

        // Split a formatted number into its parts, given the locale's symbols
        const numberTokens = (text, symbols) => {
            const parts = [];
            let seenDecimal = false;
            const regex = /\p{Nd}+|[\s\S]/gu;
            let match;
            while ((match = regex.exec(text)) !== null) {
                const token = match[0];
                if (/^\p{Nd}+$/u.test(token)) {
                    const type = seenDecimal ? "fraction" : "integer";
                    const last = parts[parts.length - 1];
                    if (last && last.type === type) last.value += token;
                    else parts.push({ type, value: token });
                } else if (token === symbols.decimal) {
                    seenDecimal = true;
                    parts.push({ type: "decimal", value: token });
                } else if (token === symbols.group) {
                    parts.push({ type: "group", value: token });
                } else if (token === "-" || token === "−") {
                    parts.push({ type: "minusSign", value: token });
                } else if (token === "+") {
                    parts.push({ type: "plusSign", value: token });
                } else if (token === "E") {
                    parts.push({ type: "exponentSeparator", value: token });
                } else if (/\p{L}/u.test(token)) {
                    const last = parts[parts.length - 1];
                    if (last && last.type === "compact") last.value += token;
                    else parts.push({ type: "compact", value: token });
                } else {
                    const last = parts[parts.length - 1];
                    if (last && last.type === "literal") last.value += token;
                    else parts.push({ type: "literal", value: token });
                }
            }
            if (parts.length === 1 && parts[0].type === "compact") {
                parts[0].type = text === "NaN" ? "nan" : "infinity";
            }
            return parts;
        };

        function NumberFormat(locales = undefined, options = undefined) {
            if (!new.target) return new NumberFormat(locales, options);
            const opts = optionsObject(options);
            const style = opts.style === undefined ? "decimal" : String(opts.style);
            if (!["decimal", "percent", "currency", "unit"].includes(style)) {
                throw new RangeError(`Value ${style} out of range for Intl.NumberFormat options property style`);
            }
            const base = { style: "decimal" };
            for (const name of digitOptions) {
                if (opts[name] !== undefined) base[name] = opts[name];
            }
            let currency;
            let unit;
            if (style === "currency") {
                if (opts.currency === undefined) throw new TypeError("Currency code is required with currency style.");
                currency = String(opts.currency).toUpperCase();
                if (!/^[A-Z]{3}$/.test(currency)) throw new RangeError(`Invalid currency code : ${opts.currency}`);
                const digits = currencyDigits[currency] ?? 2;
                if (base.minimumSignificantDigits === undefined && base.maximumSignificantDigits === undefined) {
                    if (base.minimumFractionDigits === undefined) {
                        base.minimumFractionDigits = base.maximumFractionDigits === undefined ? digits : Math.min(digits, base.maximumFractionDigits);
                    }
                    if (base.maximumFractionDigits === undefined) {
                        base.maximumFractionDigits = Math.max(digits, base.minimumFractionDigits);
                    }
                }
            } else if (style === "percent") {
                if (base.maximumFractionDigits === undefined && base.maximumSignificantDigits === undefined) {
                    base.maximumFractionDigits = Math.max(0, base.minimumFractionDigits ?? 0);
                }
            } else if (style === "unit") {
                if (opts.unit === undefined) throw new TypeError("Unit is required with unit style.");
                unit = String(opts.unit);
            }
            const inner = new NativeNumberFormat(locales, base);
            const locale = inner.resolvedOptions().locale;
            const sample = new NativeNumberFormat(locale, { useGrouping: true, minimumFractionDigits: 1 }).format(12345.5);
            const symbols = {
                decimal: sample.match(/\p{Nd}([^\p{Nd}])\p{Nd}$/u)?.[1] ?? ".",
                group: sample.match(/^\p{Nd}+([^\p{Nd}])\p{Nd}/u)?.[1] ?? ",",
            };
            const state = {
                inner,
                locale,
                symbols,
                style,
                currency,
                currencyDisplay: opts.currencyDisplay === undefined ? "symbol" : String(opts.currencyDisplay),
                currencySign: opts.currencySign === undefined ? "standard" : String(opts.currencySign),
                unit,
                unitDisplay: opts.unitDisplay === undefined ? "short" : String(opts.unitDisplay),
            };
            state.formatBound = (value) => partsToString(numberParts(state, value));
            numberStates.set(this, state);
        }
        const partsToString = (parts) => parts.map((part) => part.value).join("");
        const toNumeric = (value) => (typeof value === "bigint" ? value : Number(value));
        const numberParts = (state, value) => {
            let number = toNumeric(value);
            if (state.style === "percent") number = typeof number === "bigint" ? number * 100n : number * 100;
            const parts = numberTokens(state.inner.format(number), state.symbols);
            const signIndex = parts.findIndex((part) => part.type === "minusSign" || part.type === "plusSign");
            const sign = signIndex === 0 ? parts.shift() : null;
            const amount = parts;
            const withSign = (before, after) => [...(sign ? [sign] : []), ...before, ...amount, ...after];
            const decimalComma = state.symbols.decimal === ",";
            switch (state.style) {
                case "percent": {
                    const space = spacedPercent.has(language(state.locale)) || spacedPercent.has(state.locale);
                    return withSign([], [...(space ? [{ type: "literal", value: NBSP }] : []), { type: "percentSign", value: "%" }]);
                }
                case "currency": {
                    const code = state.currency;
                    const region = state.locale.split("-")[1];
                    let symbol;
                    switch (state.currencyDisplay) {
                        case "code":
                            symbol = code;
                            break;
                        case "name": {
                            const names = currencyNames[code];
                            const plural = !(Math.abs(Number(number)) === 1);
                            const name = names ? names[plural ? 1 : 0] : code;
                            return [...(sign ? [sign] : []), ...amount, { type: "literal", value: " " }, { type: "currency", value: name }];
                        }
                        case "narrowSymbol":
                            symbol = narrowSymbols[code] ?? currencySymbols[code] ?? code;
                            break;
                        default:
                            symbol = region && code.startsWith(region) && narrowSymbols[code] ? narrowSymbols[code] : currencySymbols[code] ?? code;
                    }
                    const alphabetic = /^\p{L}+$/u.test(symbol);
                    const currencyPart = { type: "currency", value: symbol };
                    if (decimalComma) return withSign([], [{ type: "literal", value: NBSP }, currencyPart]);
                    return withSign([currencyPart, ...(alphabetic ? [{ type: "literal", value: NBSP }] : [])], []);
                }
                case "unit": {
                    const names = units[state.unit] ?? [state.unit, state.unit];
                    const plural = Math.abs(Number(number)) !== 1;
                    if (state.unitDisplay === "long") {
                        const name = plural ? names[2] ?? names[1] + "s" : names[1];
                        return withSign([], [{ type: "literal", value: " " }, { type: "unit", value: name }]);
                    }
                    let short = names[0];
                    if (short === "day" || short === "byte" || short === "bit") short = plural ? short + "s" : short;
                    const tight = state.unitDisplay === "narrow" || /^[°%]/.test(short);
                    return withSign([], [...(tight ? [] : [{ type: "literal", value: " " }]), { type: "unit", value: short }]);
                }
                default:
                    return [...(sign ? [sign] : []), ...amount];
            }
        };
        NumberFormat.prototype.formatToParts = function formatToParts(value) {
            return numberParts(numberState(this), value);
        };
        NumberFormat.prototype.formatRange = function formatRange(start, end) {
            const state = numberState(this);
            return `${state.formatBound(start)}–${state.formatBound(end)}`;
        };
        NumberFormat.prototype.resolvedOptions = function resolvedOptions() {
            const state = numberState(this);
            const options = { ...state.inner.resolvedOptions(), style: state.style };
            if (state.style === "currency") {
                Object.assign(options, { currency: state.currency, currencyDisplay: state.currencyDisplay, currencySign: state.currencySign });
            }
            if (state.style === "unit") Object.assign(options, { unit: state.unit, unitDisplay: state.unitDisplay });
            return options;
        };
        defineFormatGetter(NumberFormat, "format", numberState);
        NumberFormat.supportedLocalesOf = NativeNumberFormat.supportedLocalesOf;
        Object.defineProperty(NumberFormat.prototype, Symbol.toStringTag, { value: "Intl.NumberFormat", configurable: true });
        Intl.NumberFormat = NumberFormat;

        Object.defineProperty(Number.prototype, "toLocaleString", {
            configurable: true,
            writable: true,
            value: function toLocaleString(locales = undefined, options = undefined) {
                return new NumberFormat(locales, options).format(Number.prototype.valueOf.call(this));
            },
        });

        // ---- DateTimeFormat
        // The local time zone (Boa formats in UTC by default)
        const localTimeZone = (() => {
            try {
                const id = Temporal.Now.timeZoneId();
                if (id && id.toLowerCase() !== "utc") {
                    new NativeDateTimeFormat("en", { timeZone: id });
                    return id;
                }
            } catch {}
            return null;
        })();
        // A fixed-offset time zone with the local offset at `date`
        const offsetZone = (date) => {
            const offset = -new Date(date).getTimezoneOffset();
            if (!Number.isFinite(offset)) return "UTC";
            const sign = offset < 0 ? "-" : "+";
            const minutes = Math.abs(offset);
            return `${sign}${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
        };
        const gmtName = (date) => {
            const offset = -new Date(date).getTimezoneOffset();
            if (!offset) return "GMT";
            const minutes = Math.abs(offset);
            const rest = minutes % 60 ? ":" + String(minutes % 60).padStart(2, "0") : "";
            return `GMT${offset < 0 ? "-" : "+"}${Math.floor(minutes / 60)}${rest}`;
        };
        const dateFields = ["weekday", "era", "year", "month", "day"];
        const timeFields = ["dayPeriod", "hour", "minute", "second", "fractionalSecondDigits"];
        const allFields = [...dateFields, ...timeFields, "timeZoneName"];
        const dateStates = new WeakMap();
        const dateState = (object) => {
            const state = dateStates.get(object);
            if (!state) throw new TypeError("Method called on incompatible receiver");
            return state;
        };
        const toTime = (date) => {
            const time = date === undefined ? Date.now() : Number(date instanceof Date ? date.getTime() : date);
            if (!Number.isFinite(time)) throw new RangeError("Invalid time value");
            return time;
        };

        function DateTimeFormat(locales = undefined, options = undefined) {
            if (!new.target) return new DateTimeFormat(locales, options);
            const opts = {};
            const given = optionsObject(options);
            for (const name of [...allFields, "dateStyle", "timeStyle", "timeZone", "hour12", "hourCycle", "calendar", "numberingSystem", "localeMatcher", "formatMatcher"]) {
                if (given[name] !== undefined) opts[name] = given[name];
            }
            const timeZoneName = opts.timeZoneName;
            delete opts.timeZoneName;
            const local = opts.timeZone === undefined;
            if (!local && String(opts.timeZone).toLowerCase() === "utc") opts.timeZone = "UTC";
            if (local && localTimeZone) opts.timeZone = localTimeZone;
            const inner = new NativeDateTimeFormat(locales, opts);
            const resolved = inner.resolvedOptions();
            const state = {
                opts,
                locale: resolved.locale,
                inner,
                // Formats for each local offset, when the time zone is not known
                byOffset: new Map(),
                fixedLocal: local && !localTimeZone,
                timeZone: local ? localTimeZone ?? "UTC" : opts.timeZone,
                timeZoneName,
            };
            state.formatBound = (date) => partsToString(dateParts(state, date));
            dateStates.set(this, state);
        }
        // The native format to use at `time`
        const innerAt = (state, time, opts = state.opts) => {
            if (!state.fixedLocal && opts === state.opts) return state.inner;
            const zone = state.fixedLocal ? offsetZone(time) : opts.timeZone;
            const key = zone + JSON.stringify(opts);
            if (!state.byOffset.has(key)) {
                state.byOffset.set(key, new NativeDateTimeFormat(state.locale, { ...opts, timeZone: zone }));
            }
            return state.byOffset.get(key);
        };
        const dateTokens = (text) => text.match(/\p{Nd}+|[\p{L}\p{M}.]+|[^\p{Nd}\p{L}\p{M}.]+/gu) ?? [];
        // A reference time whose fields differ: 2033-11-22 12:44:55.678 UTC. In
        // any time zone the day stays 21-23 and the second 55; the hour and the
        // minute are the numbers left, in that order.
        const reference = Date.UTC(2033, 10, 22, 12, 44, 55, 678);
        const typeTokens = (state, opts) => {
            const tokens = dateTokens(innerAt(state, reference, opts).format(reference));
            const names = {};
            for (const field of ["weekday", "month", "era"]) {
                if (opts[field] && !/^(numeric|2-digit)$/.test(opts[field])) {
                    try {
                        names[field] = innerAt(state, reference, { [field]: opts[field], timeZone: opts.timeZone }).format(reference);
                    } catch {}
                }
            }
            const remaining = ["hour", "minute"];
            return tokens.map((token) => {
                if (/^\p{Nd}+$/u.test(token)) {
                    const n = Number(token);
                    if (token === "2033" || token === "33") return "year";
                    if (n === 11 && !names.month) return "month";
                    if (n >= 21 && n <= 23) return "day";
                    if (n === 55) return "second";
                    if (opts.fractionalSecondDigits && /^6/.test(token)) return "fractionalSecond";
                    return remaining.shift() ?? "literal";
                }
                for (const [field, name] of Object.entries(names)) {
                    if (name === token || name.includes(token)) return field;
                }
                if (/^[ap]\.?\s?m\.?$/iu.test(token) || /^(午前|午後|오전|오후|上午|下午)$/u.test(token)) return "dayPeriod";
                return "literal";
            });
        };
        // Boa shortens numeric years to two digits and ignores `hour12: false`
        const fixParts = (state, parts, time) => {
            const opts = state.opts;
            if (opts.year === "numeric") {
                const year = parts.find((part) => part.type === "year");
                if (year && year.value.length === 2) {
                    const utcYear = new Date(time).getUTCFullYear();
                    let full = utcYear - (utcYear % 100) + Number(year.value);
                    if (full - utcYear > 50) full -= 100;
                    if (utcYear - full > 50) full += 100;
                    year.value = String(full);
                }
            }
            const wants24 = opts.hour12 === false || opts.hourCycle === "h23" || opts.hourCycle === "h24";
            const period = parts.findIndex((part) => part.type === "dayPeriod");
            const hour = parts.find((part) => part.type === "hour");
            if (wants24 && period !== -1 && hour) {
                const pm = /^p|午後|오후|下午/iu.test(parts[period].value);
                let h = Number(hour.value) % 12 + (pm ? 12 : 0);
                if (opts.hourCycle === "h24" && h === 0) h = 24;
                hour.value = opts.minute !== undefined || opts.hour === "2-digit" ? String(h).padStart(2, "0") : String(h);
                parts.splice(period, 1);
                const before = parts[period - 1];
                if (before && before.type === "literal") {
                    before.value = before.value.replace(/[\s\u202f]+$/u, "");
                    if (!before.value) parts.splice(period - 1, 1);
                }
            }
            return parts;
        };
        const dateParts = (state, date) => {
            const time = toTime(date);
            const text = innerAt(state, time).format(time);
            let parts = [{ type: "literal", value: text }];
            const tokens = dateTokens(text);
            try {
                const types = typeTokens(state, state.opts);
                if (types.length === tokens.length) {
                    parts = [];
                    tokens.forEach((value, index) => {
                        const type = types[index];
                        const last = parts[parts.length - 1];
                        if (type === "literal" && last && last.type === "literal") last.value += value;
                        else parts.push({ type, value });
                    });
                    parts = fixParts(state, parts, time);
                }
            } catch {}
            if (state.timeZoneName) {
                const local = state.fixedLocal || state.timeZone === localTimeZone;
                const name = local ? gmtName(time) : state.timeZone === "UTC" ? "UTC" : state.timeZone;
                parts.push({ type: "literal", value: " " }, { type: "timeZoneName", value: name });
            }
            return parts;
        };
        DateTimeFormat.prototype.formatToParts = function formatToParts(date) {
            return dateParts(dateState(this), date);
        };
        DateTimeFormat.prototype.formatRange = function formatRange(start, end) {
            const state = dateState(this);
            return `${state.formatBound(start)} – ${state.formatBound(end)}`;
        };
        DateTimeFormat.prototype.resolvedOptions = function resolvedOptions() {
            const state = dateState(this);
            const options = { ...state.inner.resolvedOptions(), timeZone: state.timeZone };
            for (const field of allFields) {
                if (state.opts[field] !== undefined) options[field] = state.opts[field];
            }
            if (state.timeZoneName) options.timeZoneName = state.timeZoneName;
            for (const name of ["dateStyle", "timeStyle"]) {
                if (state.opts[name] !== undefined) options[name] = state.opts[name];
            }
            return options;
        };
        defineFormatGetter(DateTimeFormat, "format", dateState);
        DateTimeFormat.supportedLocalesOf = NativeDateTimeFormat.supportedLocalesOf;
        Object.defineProperty(DateTimeFormat.prototype, Symbol.toStringTag, { value: "Intl.DateTimeFormat", configurable: true });
        Intl.DateTimeFormat = DateTimeFormat;

        const dateDefaults = { year: "numeric", month: "numeric", day: "numeric" };
        const timeDefaults = { hour: "numeric", minute: "numeric", second: "numeric" };
        const localeMethod = (name, required, defaults) => {
            Object.defineProperty(Date.prototype, name, {
                configurable: true,
                writable: true,
                value: function (locales = undefined, options = undefined) {
                    const time = Date.prototype.getTime.call(this);
                    if (Number.isNaN(time)) return "Invalid Date";
                    const opts = { ...optionsObject(options) };
                    const hasField = (fields) => fields.some((field) => opts[field] !== undefined);
                    const needed = required === "any" ? [...dateFields, ...timeFields] : required === "date" ? dateFields : timeFields;
                    if (!hasField(needed) && opts.dateStyle === undefined && opts.timeStyle === undefined) Object.assign(opts, defaults);
                    return new DateTimeFormat(locales, opts).format(time);
                },
            });
        };
        localeMethod("toLocaleString", "any", { ...dateDefaults, ...timeDefaults });
        localeMethod("toLocaleDateString", "date", dateDefaults);
        localeMethod("toLocaleTimeString", "time", timeDefaults);

        // ---- RelativeTimeFormat
        const relativeUnits = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
        const relativeWords = {
            en: {
                long: { second: ["second", "seconds"], minute: ["minute", "minutes"], hour: ["hour", "hours"], day: ["day", "days"], week: ["week", "weeks"], month: ["month", "months"], quarter: ["quarter", "quarters"], year: ["year", "years"] },
                short: { second: ["sec.", "sec."], minute: ["min.", "min."], hour: ["hr.", "hr."], day: ["day", "days"], week: ["wk.", "wk."], month: ["mo.", "mo."], quarter: ["qtr.", "qtrs."], year: ["yr.", "yr."] },
                future: (n) => `in ${n}`,
                past: (n) => `${n} ago`,
                auto: {
                    second: { 0: "now" }, minute: { 0: "this minute" }, hour: { 0: "this hour" },
                    day: { "-1": "yesterday", 0: "today", 1: "tomorrow" },
                    week: { "-1": "last week", 0: "this week", 1: "next week" },
                    month: { "-1": "last month", 0: "this month", 1: "next month" },
                    quarter: { "-1": "last quarter", 0: "this quarter", 1: "next quarter" },
                    year: { "-1": "last year", 0: "this year", 1: "next year" },
                },
            },
            it: {
                long: { second: ["secondo", "secondi"], minute: ["minuto", "minuti"], hour: ["ora", "ore"], day: ["giorno", "giorni"], week: ["settimana", "settimane"], month: ["mese", "mesi"], quarter: ["trimestre", "trimestri"], year: ["anno", "anni"] },
                short: { second: ["sec.", "sec."], minute: ["min.", "min."], hour: ["h", "h"], day: ["g", "gg"], week: ["sett.", "sett."], month: ["mese", "mesi"], quarter: ["trim.", "trim."], year: ["anno", "anni"] },
                future: (n) => `tra ${n}`,
                past: (n) => `${n} fa`,
                auto: {
                    second: { 0: "ora" }, minute: { 0: "questo minuto" }, hour: { 0: "quest’ora" },
                    day: { "-2": "l’altro ieri", "-1": "ieri", 0: "oggi", 1: "domani", 2: "dopodomani" },
                    week: { "-1": "settimana scorsa", 0: "questa settimana", 1: "settimana prossima" },
                    month: { "-1": "mese scorso", 0: "questo mese", 1: "mese prossimo" },
                    quarter: { "-1": "trimestre scorso", 0: "questo trimestre", 1: "trimestre prossimo" },
                    year: { "-1": "anno scorso", 0: "quest’anno", 1: "anno prossimo" },
                },
            },
        };
        const relativeStates = new WeakMap();
        class RelativeTimeFormat {
            constructor(locales = undefined, options = undefined) {
                const opts = optionsObject(options);
                const requested = Array.isArray(locales) ? locales[0] : locales;
                const locale = new NativeNumberFormat(requested).resolvedOptions().locale;
                const lang = relativeWords[language(locale)] ? language(locale) : "en";
                relativeStates.set(this, {
                    locale: lang === language(locale) ? locale : "en",
                    words: relativeWords[lang],
                    style: opts.style === undefined ? "long" : String(opts.style),
                    numeric: opts.numeric === undefined ? "always" : String(opts.numeric),
                    numbers: new NumberFormat(lang === language(locale) ? locale : "en"),
                });
            }
            #parts(value, unit) {
                const state = relativeStates.get(this);
                if (!state) throw new TypeError("Method called on incompatible receiver");
                value = Number(value);
                if (!Number.isFinite(value)) throw new RangeError("Invalid value");
                unit = String(unit).replace(/s$/, "");
                if (!relativeUnits.includes(unit)) throw new RangeError(`Invalid unit argument '${unit}'`);
                if (state.numeric === "auto") {
                    const phrase = state.words.auto[unit]?.[String(value)];
                    if (phrase !== undefined && !Object.is(value, -0)) return [{ type: "literal", value: phrase }];
                }
                const past = value < 0 || Object.is(value, -0);
                const amount = Math.abs(value);
                const names = state.words[state.style === "long" ? "long" : "short"][unit];
                const number = state.numbers.formatToParts(amount).map((part) => ({ ...part, unit }));
                const placeholder = "\u0000";
                const template = (past ? state.words.past : state.words.future)(`${placeholder} ${names[amount === 1 ? 0 : 1]}`);
                const [before, after] = template.split(placeholder);
                return [
                    ...(before ? [{ type: "literal", value: before }] : []),
                    ...number,
                    ...(after ? [{ type: "literal", value: after }] : []),
                ];
            }
            format(value, unit) {
                return partsToString(this.#parts(value, unit));
            }
            formatToParts(value, unit) {
                return this.#parts(value, unit);
            }
            resolvedOptions() {
                const state = relativeStates.get(this);
                return { locale: state.locale, style: state.style, numeric: state.numeric, numberingSystem: "latn" };
            }
            static supportedLocalesOf(locales) {
                return NativeNumberFormat.supportedLocalesOf(locales).filter((locale) => relativeWords[language(locale)]);
            }
        }
        Object.defineProperty(RelativeTimeFormat.prototype, Symbol.toStringTag, { value: "Intl.RelativeTimeFormat", configurable: true });
        Intl.RelativeTimeFormat ??= RelativeTimeFormat;

        // ---- DisplayNames: no names are known, so codes are returned
        if (typeof Intl.DisplayNames !== "function") {
            class DisplayNames {
                #type;
                #fallback;
                #locale;
                constructor(locales, options) {
                    const opts = optionsObject(options);
                    if (opts.type === undefined) throw new TypeError("Required option 'type' is missing");
                    this.#type = String(opts.type);
                    this.#fallback = opts.fallback === undefined ? "code" : String(opts.fallback);
                    this.#locale = new NativeNumberFormat(locales).resolvedOptions().locale;
                }
                of(code) {
                    return this.#fallback === "none" ? undefined : String(code);
                }
                resolvedOptions() {
                    return { locale: this.#locale, style: "long", type: this.#type, fallback: this.#fallback };
                }
                static supportedLocalesOf(locales) {
                    return NativeNumberFormat.supportedLocalesOf(locales);
                }
            }
            Intl.DisplayNames = DisplayNames;
        }

        // ---- Segmenter: word segmentation (Boa lacks the dictionary data)
        if (typeof Intl.Segmenter === "function") {
            const NativeSegmenter = Intl.Segmenter;
            const wordSegments = (input) => {
                const segments = [];
                const regex = /[\p{L}\p{N}\p{M}_]+(?:['’.][\p{L}\p{N}\p{M}_]+)*|\s+|[\s\S]/gu;
                let match;
                while ((match = regex.exec(input)) !== null) {
                    segments.push({ segment: match[0], index: match.index, input, isWordLike: /^[\p{L}\p{N}_]/u.test(match[0]) });
                }
                return segments;
            };
            const Segmenter = function Segmenter(locales = undefined, options = undefined) {
                if (!new.target) throw new TypeError("Constructor Intl.Segmenter requires 'new'");
                const opts = optionsObject(options);
                const granularity = opts.granularity === undefined ? "grapheme" : String(opts.granularity);
                if (granularity !== "word") return new NativeSegmenter(locales, options);
                const locale = new NativeNumberFormat(locales).resolvedOptions().locale;
                const segmenter = Object.create(Segmenter.prototype);
                segmenter.segment = (string) => {
                    const input = String(string);
                    const segments = wordSegments(input);
                    return {
                        containing(index = 0) {
                            const n = Number(index);
                            return segments.find((s) => n >= s.index && n < s.index + s.segment.length);
                        },
                        [Symbol.iterator]() {
                            return segments[Symbol.iterator]();
                        },
                    };
                };
                segmenter.resolvedOptions = () => ({ locale, granularity });
                return segmenter;
            };
            Segmenter.prototype = NativeSegmenter.prototype;
            Segmenter.supportedLocalesOf = NativeSegmenter.supportedLocalesOf;
            Intl.Segmenter = Segmenter;
        }
    }
