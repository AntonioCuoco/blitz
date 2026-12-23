//! Synchronous ES module loading, caching, and evaluation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use boa_engine::builtins::promise::PromiseState;
use boa_engine::module::{Module, ModuleLoader, ModuleRequest, Referrer};
use boa_engine::object::builtins::JsPromise;
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{
    Context, JsError, JsNativeError, JsResult, JsString, NativeFunction, Source, js_string,
};
use url::Url;

use super::event_loop::run_script;
use super::{ScriptRuntime, events::report_js_error};
use crate::fetch::{FetchError, ScriptFetcher, document_may_load};

/// A [`ModuleLoader`] which fetches ES module imports synchronously via the
/// document's [`ScriptFetcher`], resolving specifiers as URLs (relative to the
/// importing module, or to the document base URL).
pub(super) struct BlitzModuleLoader {
    fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    base_url: Option<Url>,
    /// Modules already fetched and parsed, keyed by resolved URL. Serving
    /// repeat imports from here breaks import cycles (e.g. `a.js` importing
    /// `b.js` which imports `a.js`), which would otherwise load forever.
    modules: RefCell<HashMap<Url, Module>>,
    /// The document's import maps (see [`crate::importmap`]).
    import_map: RefCell<crate::importmap::ImportMap>,
}

impl BlitzModuleLoader {
    pub(super) fn new(fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>, base_url: Option<Url>) -> Self {
        Self {
            fetcher,
            base_url,
            modules: RefCell::new(HashMap::new()),
            import_map: RefCell::new(crate::importmap::ImportMap::default()),
        }
    }

    /// Resolve an import against the importing module (or the document base
    /// URL), through the document's import maps.
    fn resolve_specifier(&self, referrer: &Referrer, specifier: &str) -> Result<Url, String> {
        let referrer_url = referrer
            .path()
            .and_then(|path| path.to_str())
            .and_then(|path| Url::parse(path).ok());
        let Some(base) = referrer_url.or_else(|| self.base_url.clone()) else {
            return Url::parse(specifier).map_err(|_| format!("could not resolve module specifier {specifier:?}"));
        };
        self.import_map.borrow().resolve(specifier, &base)
    }

    /// Add an import map (the text of a `<script type="importmap">`).
    pub(super) fn add_import_map(&self, json: &str, base: &Url) -> Result<(), String> {
        self.import_map.borrow_mut().merge(json, base)
    }

    fn get(&self, url: &Url) -> Option<Module> {
        self.modules.borrow().get(url).cloned()
    }

    fn insert(&self, url: Url, module: Module) {
        self.modules.borrow_mut().insert(url, module);
    }
}

impl ModuleLoader for BlitzModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let specifier = request.specifier().to_std_string_escaped();
        let url = self
            .resolve_specifier(&referrer, &specifier)
            .map_err(|message| JsError::from(JsNativeError::typ().with_message(message)))?;
        if let Some(module) = self.get(&url) {
            return Ok(module);
        }
        let result = if document_may_load(self.base_url.as_ref(), &url) {
            self.fetcher.borrow().fetch(&url)
        } else {
            Err(FetchError::Forbidden(url.clone()))
        };
        let code = result.map_err(|error| {
            JsError::from(
                JsNativeError::typ().with_message(format!("failed to fetch module {url}: {error}")),
            )
        })?;
        crate::limits::check_source(&code)?;
        let source = Source::from_reader(code.as_bytes(), Some(Path::new(url.as_str())));
        let module = Module::parse(source, None, &mut context.borrow_mut())?;
        self.insert(url, module.clone());
        Ok(module)
    }

    /// Populate `import.meta` for a module: `url` (the module's own URL, or the
    /// document base URL for inline modules) and `resolve(specifier)`. Bundlers
    /// and dev servers (e.g. Vite) build asset URLs with
    /// `new URL(path, import.meta.url)`, which throws when `url` is missing.
    fn init_import_meta(
        self: Rc<Self>,
        import_meta: &JsObject,
        module: &Module,
        context: &mut Context,
    ) {
        let module_url = module
            .path()
            .and_then(|path| path.to_str())
            .and_then(|path| Url::parse(path).ok())
            .or_else(|| self.base_url.clone());
        let Some(module_url) = module_url else {
            return;
        };
        let _ = import_meta.create_data_property_or_throw(
            js_string!("url"),
            JsString::from(module_url.as_str()),
            context,
        );
        let resolve = NativeFunction::from_copy_closure_with_captures(
            |_, args, base: &String, context| {
                let specifier = args
                    .first()
                    .cloned()
                    .unwrap_or_default()
                    .to_string(context)?
                    .to_std_string_escaped();
                let resolved = Url::parse(&specifier)
                    .or_else(|_| Url::parse(base).and_then(|base| base.join(&specifier)));
                match resolved {
                    Ok(url) => Ok(JsString::from(url.as_str()).into()),
                    Err(_) => Err(JsNativeError::typ()
                        .with_message(format!("could not resolve module specifier {specifier:?}"))
                        .into()),
                }
            },
            module_url.to_string(),
        );
        let resolve = FunctionObjectBuilder::new(context.realm(), resolve)
            .name(js_string!("resolve"))
            .length(1)
            .build();
        let _ = import_meta.create_data_property_or_throw(js_string!("resolve"), resolve, context);
    }
}

impl ScriptRuntime {
    /// Perform a microtask checkpoint and return the state of `promise`, a
    /// promise of the engine whose rejection is reported here as an `error`
    /// event, never as `unhandledrejection` (see
    /// [`PromiseRejections::handle_in_engine`](crate::promise_rejections::PromiseRejections::handle_in_engine)).
    fn settle_engine_promise(&mut self, promise: &JsPromise, description: &str) -> PromiseState {
        let object = crate::promise_rejections::promise_object(promise);
        let rejections = Rc::clone(&self.ctx.state.borrow().promise_rejections);
        if let Some(object) = &object {
            rejections.borrow_mut().handle_in_engine(object);
        }
        self.perform_microtask_checkpoint(description);
        let state = promise.state();
        if let Some(object) = &object {
            rejections.borrow_mut().done_handling_in_engine(object);
        }
        state
    }

    /// Evaluate an ES module script: parse it, load its imports (via the module
    /// loader), then link and evaluate it. Uncaught errors are logged (but not
    /// propagated), matching [`eval`](Self::eval).
    pub fn eval_module(&mut self, code: &str, url: Option<&Url>) {
        let description = url
            .map(Url::as_str)
            .unwrap_or("<inline module>")
            .to_string();
        let path = url.map(|url| Path::new(url.as_str()));
        let source = Source::from_reader(code.as_bytes(), path);

        let parsed = crate::limits::check_source(code)
            .and_then(|()| Module::parse(source, None, &mut self.context));
        let module = match parsed {
            Ok(module) => module,
            Err(error) => {
                report_js_error(&self.ctx, &mut self.context, &description, &error);
                return;
            }
        };
        // Register the module so that imports resolving to this URL (including
        // circular ones) reuse it rather than re-fetching
        if let Some(url) = url
            && self.module_loader.get(url).is_none()
        {
            self.module_loader.insert(url.clone(), module.clone());
        }

        // Load, link and evaluate step by step rather than with Boa's
        // `load_link_evaluate`, which chains the steps with `JsPromise::then`
        // and panics ("`then` cannot fail for a native `JsPromise`") when the
        // page has replaced `Promise` (polyfills such as core-js do).
        let loaded = module.load(&mut self.context);
        match self.settle_engine_promise(&loaded, &description) {
            PromiseState::Fulfilled(_) => {}
            PromiseState::Rejected(reason) => {
                report_js_error(&self.ctx, &mut self.context, &description, &JsError::from_opaque(reason));
                return;
            }
            PromiseState::Pending => {
                let error = JsError::from_opaque(boa_engine::js_string!("module dependencies did not finish loading").into());
                report_js_error(&self.ctx, &mut self.context, &description, &error);
                return;
            }
        }
        if let Err(error) = module.link(&mut self.context) {
            report_js_error(&self.ctx, &mut self.context, &description, &error);
            return;
        }
        let promise = match run_script(&self.ctx, &mut self.context, |context| module.evaluate(context)) {
            Ok(promise) => promise,
            Err(error) => {
                report_js_error(&self.ctx, &mut self.context, &description, &error);
                return;
            }
        };
        if let PromiseState::Rejected(reason) = self.settle_engine_promise(&promise, &description) {
            report_js_error(
                &self.ctx,
                &mut self.context,
                &description,
                &JsError::from_opaque(reason),
            );
        }
    }
}
