//! Import maps (`<script type="importmap">`), per the HTML spec: they tell
//! the module loader where bare specifiers such as `import "react"` live.
//! GitHub, Shopify themes and many apps without a bundler rely on them.
//!
//! Supported: `imports` and `scopes`, exact keys and prefix keys ending in
//! `/`, several maps merged in order (earlier entries win, as in browsers).
//! Not supported: `integrity`.

use url::Url;

/// One specifier map: (normalized key, target or `None` for a blocked entry).
type SpecifierMap = Vec<(String, Option<Url>)>;

#[derive(Default, Debug)]
pub(crate) struct ImportMap {
    imports: SpecifierMap,
    /// (scope prefix URL, its specifier map), most specific first.
    scopes: Vec<(String, SpecifierMap)>,
}

/// A specifier that is a URL or a path relative to `base` (`/x`, `./x`, `../x`).
fn as_url(specifier: &str, base: &Url) -> Option<Url> {
    if specifier.starts_with('/') || specifier.starts_with("./") || specifier.starts_with("../") {
        return base.join(specifier).ok();
    }
    Url::parse(specifier).ok()
}

fn parse_map(value: &serde_json::Value, base: &Url) -> SpecifierMap {
    let mut out: SpecifierMap = Vec::new();
    let Some(object) = value.as_object() else { return out };
    for (key, target) in object {
        if key.is_empty() {
            continue;
        }
        let key = as_url(key, base).map(|u| u.to_string()).unwrap_or_else(|| key.clone());
        let target = target.as_str().and_then(|t| as_url(t, base));
        // A prefix key must map to a prefix target.
        let target = target.filter(|t| !key.ends_with('/') || t.as_str().ends_with('/'));
        out.push((key, target));
    }
    // Longest keys first, so that the most specific prefix wins.
    out.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
    out
}

fn match_specifier(map: &SpecifierMap, normalized: &str) -> Option<Result<Url, String>> {
    for (key, target) in map {
        if key == normalized {
            return Some(target.clone().ok_or_else(|| format!("import map blocks {normalized:?}")));
        }
        if key.ends_with('/') && normalized.starts_with(key.as_str()) {
            let rest = &normalized[key.len()..];
            return Some(match target {
                Some(t) => t.join(rest).map_err(|e| format!("{normalized:?}: {e}")),
                None => Err(format!("import map blocks {normalized:?}")),
            });
        }
    }
    None
}

impl ImportMap {
    /// Add the map in `json` (resolved against `base`); entries already
    /// present are kept, as when a browser merges several import maps.
    pub(crate) fn merge(&mut self, json: &str, base: &Url) -> Result<(), String> {
        let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("invalid import map: {e}"))?;
        let imports = value.get("imports").map(|v| parse_map(v, base)).unwrap_or_default();
        for (key, target) in imports {
            if !self.imports.iter().any(|(k, _)| *k == key) {
                self.imports.push((key, target));
            }
        }
        self.imports.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
        if let Some(scopes) = value.get("scopes").and_then(|s| s.as_object()) {
            for (scope, map) in scopes {
                let Some(scope_url) = as_url(scope, base).or_else(|| base.join(scope).ok()) else { continue };
                let scope = scope_url.to_string();
                if !self.scopes.iter().any(|(s, _)| *s == scope) {
                    self.scopes.push((scope, parse_map(map, base)));
                }
            }
            self.scopes.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
        }
        Ok(())
    }

    /// Resolve `specifier` imported from a module at `referrer`.
    pub(crate) fn resolve(&self, specifier: &str, referrer: &Url) -> Result<Url, String> {
        let url = as_url(specifier, referrer);
        let normalized = url.as_ref().map(|u| u.to_string()).unwrap_or_else(|| specifier.to_string());
        for (scope, map) in &self.scopes {
            let applies = if scope.ends_with('/') { referrer.as_str().starts_with(scope.as_str()) } else { referrer.as_str() == scope };
            if applies && let Some(result) = match_specifier(map, &normalized) {
                return result;
            }
        }
        if let Some(result) = match_specifier(&self.imports, &normalized) {
            return result;
        }
        url.ok_or_else(|| {
            format!("failed to resolve module specifier {specifier:?}: relative references must start with \"/\", \"./\" or \"../\"")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com/app/index.html").unwrap()
    }

    #[test]
    fn bare_specifiers_need_a_map() {
        let map = ImportMap::default();
        let r = Url::parse("https://example.com/app/main.js").unwrap();
        assert_eq!(map.resolve("./a.js", &r).unwrap().as_str(), "https://example.com/app/a.js");
        assert_eq!(map.resolve("/b.js", &r).unwrap().as_str(), "https://example.com/b.js");
        assert_eq!(map.resolve("https://cdn.x/c.js", &r).unwrap().as_str(), "https://cdn.x/c.js");
        assert!(map.resolve("react", &r).unwrap_err().contains("must start with"));
    }

    #[test]
    fn imports_and_scopes() {
        let mut map = ImportMap::default();
        map.merge(
            r#"{
              "imports": {
                "react": "https://cdn.x/react.js",
                "react/": "https://cdn.x/react/",
                "lodash": "./vendor/lodash.js",
                "./old.js": "./new.js",
                "blocked": null
              },
              "scopes": { "/app/legacy/": { "react": "https://cdn.x/react-16.js" } }
            }"#,
            &base(),
        )
        .unwrap();
        let r = Url::parse("https://example.com/app/main.js").unwrap();
        assert_eq!(map.resolve("react", &r).unwrap().as_str(), "https://cdn.x/react.js");
        assert_eq!(map.resolve("react/jsx-runtime", &r).unwrap().as_str(), "https://cdn.x/react/jsx-runtime");
        assert_eq!(map.resolve("lodash", &r).unwrap().as_str(), "https://example.com/app/vendor/lodash.js");
        assert_eq!(map.resolve("./old.js", &r).unwrap().as_str(), "https://example.com/app/new.js");
        assert!(map.resolve("blocked", &r).is_err());
        let legacy = Url::parse("https://example.com/app/legacy/x.js").unwrap();
        assert_eq!(map.resolve("react", &legacy).unwrap().as_str(), "https://cdn.x/react-16.js");
        // A later map does not override earlier entries.
        map.merge(r#"{"imports": {"react": "https://other/react.js", "vue": "https://cdn.x/vue.js"}}"#, &base()).unwrap();
        assert_eq!(map.resolve("react", &r).unwrap().as_str(), "https://cdn.x/react.js");
        assert_eq!(map.resolve("vue", &r).unwrap().as_str(), "https://cdn.x/vue.js");
    }
}
