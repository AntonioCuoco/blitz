//! Global registration and the ordered JavaScript bootstrap.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction, js_string};
use url::Url;

use super::{css, events, fetch, network, rendering, scripts, timers, window};
use crate::dom::node_wrapper;
use crate::state::DomCtx;

pub(super) const GEOMETRY_JS: &str = include_str!("../geometry.js");

// Concatenate into one IIFE to preserve shared lexical bindings, installation
// order, and short-circuiting on errors. Geometry remains a separate evaluation.
pub(crate) const BOOTSTRAP_JS: &str = concat!(
    "\n(function () {\n",
    include_str!("bootstrap/compat.js"),
    "\n",
    include_str!("bootstrap/url_search_params.js"),
    "\n",
    include_str!("bootstrap/window.js"),
    "\n",
    include_str!("bootstrap/fetch.js"),
    "\n",
    include_str!("bootstrap/dom_exception.js"),
    "\n",
    include_str!("bootstrap/events.js"),
    "\n",
    include_str!("bootstrap/style.js"),
    "\n",
    include_str!("bootstrap/interfaces.js"),
    "\n",
    include_str!("bootstrap/css.js"),
    "\n",
    include_str!("bootstrap/stylesheets.js"),
    "\n",
    include_str!("bootstrap/fonts.js"),
    "\n",
    include_str!("bootstrap/node_constants.js"),
    "\n",
    include_str!("bootstrap/web_apis.js"),
    "
",
    include_str!("bootstrap/dom_extras.js"),
    "
",
    include_str!("bootstrap/streams.js"),
    "
",
    include_str!("bootstrap/indexeddb.js"),
    "
",
    include_str!("bootstrap/network.js"),
    "
",
    include_str!("bootstrap/custom_elements.js"),
    "
",
    include_str!("bootstrap/intl.js"),
    "
",
    include_str!("bootstrap/limits.js"),
    "\n",
    include_str!("bootstrap/documents.js"),
    "\n",
    include_str!("bootstrap/elements.js"),
    "
",
    include_str!("bootstrap/platform.js"),
    "
",
    include_str!("bootstrap/workers.js"),
    "
",
    include_str!("bootstrap/canvas.js"),
    "
",
    include_str!("bootstrap/wasm.js"),
    "})();\n",
);

pub(super) fn register_globals(ctx: &DomCtx, base_url: Option<&Url>, context: &mut Context) {
    register_global_fn(context, "__blitz_navigator_info", 0, navigator_info);
    // Counter of the fake and partial APIs (`compatUse` in compat.js)
    register_global_fn(context, "__blitz_compat", 1, crate::compat::compat_use);
    register_global_fn(context, "__blitz_current_script", 0, |_, _, context| {
        let ctx = crate::dom::dom_ctx(context)?;
        let current = ctx.state.borrow().current_script;
        Ok(match current {
            Some(id) => node_wrapper(&ctx, id, context).into(),
            None => JsValue::null(),
        })
    });
    register_global_fn(context, "__blitz_json_depth", 1, |_, args, context| {
        let text = args
            .first()
            .cloned()
            .unwrap_or_default()
            .to_string(context)?
            .to_std_string_lossy();
        Ok(JsValue::from(
            crate::limits::nesting_depth(&text, false) as u32
        ))
    });
    register_global_fn(
        context,
        "__blitz_parse_search_params",
        1,
        parse_search_params,
    );
    // `document`
    let root_id = ctx.doc.borrow().root_node().id;
    let document_wrapper = node_wrapper(ctx, root_id, context);
    register_global(context, "document", document_wrapper.into());

    // `window` and friends (aliases for the global object)
    let global: JsValue = context.global_object().into();
    register_global(context, "window", global.clone());
    register_global(context, "self", global.clone());
    // There is only ever a single frame, so `parent` and `top` refer to the
    // window itself and `opener` is null
    register_global(context, "parent", global.clone());
    register_global(context, "top", global);
    register_global(context, "opener", JsValue::null());

    // `location`
    let location = window::build_location(base_url, context);
    register_global(context, "location", location);

    // `navigator`
    // The rest of `navigator` is filled in by web_apis.js from `__blitz_navigator_info`.
    let navigator = ObjectInitializer::new(context)
        .property(
            js_string!("userAgent"),
            JsString::from(blitz_traits::identity::user_agent()),
            Attribute::all(),
        )
        .build();
    register_global(context, "navigator", navigator.into());

    // Timers and window event listeners
    register_global_fn(context, "setTimeout", 2, timers::set_timeout);
    register_global_fn(context, "clearTimeout", 1, timers::clear_timer);
    register_global_fn(context, "setInterval", 2, timers::set_interval);
    register_global_fn(context, "clearInterval", 1, timers::clear_timer);
    register_global_fn(
        context,
        "requestAnimationFrame",
        1,
        rendering::request_animation_frame,
    );
    register_global_fn(context, "cancelAnimationFrame", 1, rendering::cancel_animation_frame);
    register_global_fn(context, "__blitz_page_hidden", 0, rendering::page_hidden);
    register_global_fn(context, "__blitz_script_force_async", 1, scripts::script_force_async);
    register_global_fn(context, "__blitz_running_parser_script", 0, scripts::running_parser_script);
    register_global_fn(context, "__blitz_mark_written_script", 1, scripts::mark_written_script);
    register_global_fn(context, "__blitz_set_script_force_async", 2, scripts::set_script_force_async);
    register_global_fn(
        context,
        "addEventListener",
        2,
        events::window_add_event_listener,
    );
    register_global_fn(
        context,
        "removeEventListener",
        2,
        events::window_remove_event_listener,
    );
    register_global_fn(context, "dispatchEvent", 1, events::window_dispatch_event);
    // Script-created events (`new Event(...)`, see the bootstrap) and their
    // dispatch at DOM nodes
    register_global_fn(
        context,
        "__blitz_create_event",
        4,
        events::create_script_event,
    );
    let node_proto = ctx.state.borrow().protos().node.clone();
    crate::dom::define_method(
        &node_proto,
        "dispatchEvent",
        1,
        events::node_dispatch_event,
        context,
    );

    // High resolution time (`performance`, see the bootstrap)
    register_global_fn(
        context,
        "__blitz_performance_now",
        0,
        window::performance_now,
    );
    register_global_fn(context, "__blitz_time_origin", 0, window::time_origin);

    // `matchMedia`, layout observers and `crypto` (see the bootstrap)
    register_global_fn(context, "__blitz_match_media", 1, rendering::match_media);
    register_global_fn(
        context,
        "__blitz_observe_layout",
        0,
        rendering::observe_layout,
    );
    register_global_fn(context, "__blitz_random_bytes", 1, rendering::random_bytes);
    // `CompressionStream` / `DecompressionStream` (streams.js)
    register_global_fn(context, "__blitz_compress", 2, super::compression::compress);
    register_global_fn(context, "__blitz_decompress", 2, super::compression::decompress);
    // `<canvas>` 2D (canvas.js)
    register_global_fn(context, "__blitz_canvas_init", 3, super::canvas::init);
    register_global_fn(context, "__blitz_canvas_fill", 7, super::canvas::fill);
    register_global_fn(context, "__blitz_canvas_stroke", 8, super::canvas::stroke);
    register_global_fn(context, "__blitz_canvas_clip", 3, super::canvas::clip);
    register_global_fn(context, "__blitz_canvas_save", 1, super::canvas::save);
    register_global_fn(context, "__blitz_canvas_restore", 2, super::canvas::restore);
    register_global_fn(context, "__blitz_canvas_draw_image", 9, super::canvas::draw_image);
    register_global_fn(context, "__blitz_canvas_get_image_data", 5, super::canvas::get_image_data);
    register_global_fn(context, "__blitz_canvas_put_image_data", 10, super::canvas::put_image_data);
    register_global_fn(context, "__blitz_canvas_png", 1, super::canvas::png);
    register_global_fn(context, "__blitz_canvas_measure_text", 3, super::canvas::measure_text);
    register_global_fn(context, "__blitz_canvas_text", 9, super::canvas::text);
    register_global_fn(context, "__blitz_canvas_source_size", 1, super::canvas::source_size);
    // `WebAssembly` (wasm.js)
    register_global_fn(context, "__blitz_wasm_validate", 1, super::wasm::validate);
    register_global_fn(context, "__blitz_wasm_compile", 1, super::wasm::compile);
    register_global_fn(context, "__blitz_wasm_module_imports", 1, super::wasm::module_imports);
    register_global_fn(context, "__blitz_wasm_module_exports", 1, super::wasm::module_exports);
    register_global_fn(context, "__blitz_wasm_custom_sections", 2, super::wasm::custom_sections);
    register_global_fn(context, "__blitz_wasm_instantiate", 2, super::wasm::instantiate);
    register_global_fn(context, "__blitz_wasm_call", 2, super::wasm::call);
    register_global_fn(context, "__blitz_wasm_func_arity", 1, super::wasm::func_arity);
    register_global_fn(context, "__blitz_wasm_memory_new", 2, super::wasm::memory_new);
    register_global_fn(context, "__blitz_wasm_memory_buffer", 1, super::wasm::memory_buffer);
    register_global_fn(context, "__blitz_wasm_memory_grow", 2, super::wasm::memory_grow);
    register_global_fn(context, "__blitz_wasm_table_new", 4, super::wasm::table_new);
    register_global_fn(context, "__blitz_wasm_table_info", 1, super::wasm::table_info);
    register_global_fn(context, "__blitz_wasm_table_get", 2, super::wasm::table_get);
    register_global_fn(context, "__blitz_wasm_table_set", 3, super::wasm::table_set);
    register_global_fn(context, "__blitz_wasm_table_grow", 3, super::wasm::table_grow);
    register_global_fn(context, "__blitz_wasm_global_new", 3, super::wasm::global_new);
    register_global_fn(context, "__blitz_wasm_global_info", 1, super::wasm::global_info);
    register_global_fn(context, "__blitz_wasm_global_get", 1, super::wasm::global_get);
    register_global_fn(context, "__blitz_wasm_global_set", 2, super::wasm::global_set);

    // `MutationObserver` (see the bootstrap): opt in to mutation delivery
    register_global_fn(
        context,
        "__blitz_observe_mutations",
        0,
        super::mutations::enable_delivery,
    );
    register_global_fn(
        context,
        "__blitz_flush_mutation_records",
        0,
        super::mutations::flush_records_for_take,
    );
    register_global_fn(
        context,
        "__blitz_wrapped_ancestors",
        1,
        super::mutations::wrapped_ancestors,
    );
    register_global_fn(context, "__blitz_has_parent", 1, super::mutations::has_parent);

    // Navigation (`location.assign`, `window.open`...) and `form.submit()`
    register_global_fn(context, "__blitz_navigate", 1, window::navigate);
    register_global_fn(context, "__blitz_submit_form", 2, window::submit_form);

    // Embedder message channel (see `ScriptDocument::take_messages`)
    register_global_fn(context, "__blitz_send_message", 1, window::send_message);

    // Synchronous resource fetch backing the bootstrap's `fetch()`
    register_global_fn(context, "__blitz_fetch_sync", 1, fetch::fetch_sync);
    register_global_fn(context, "__blitz_net_available", 0, network::net_available);
    register_global_fn(context, "__blitz_net_start", 4, network::net_start);
    register_global_fn(context, "__blitz_net_sync", 4, network::net_sync);
    register_global_fn(context, "__blitz_net_abort", 1, network::net_abort);

    // CSS property support check, used by the style Proxy's `has` trap
    register_global_fn(
        context,
        "__blitz_css_property_names",
        0,
        css::css_property_names,
    );
    register_global_fn(
        context,
        "__blitz_css_property_supported",
        1,
        css::css_property_supported,
    );

    // `getComputedStyle`
    register_global_fn(context, "getComputedStyle", 1, css::get_computed_style);
    register_global_fn(
        context,
        "getSelection",
        0,
        crate::dom::selection::get_selection,
    );
    register_global_fn(context, "__blitz_parse_transform", 1, css::parse_transform);

    // CSSOM stylesheet natives (`__blitz_sheet_*`), used by the bootstrap's
    // `CSSStyleSheet` / `CSSRule` implementation
    crate::dom::stylesheet::register(context);

    // Viewport dimensions
    register_global_accessor(context, "innerWidth", window::inner_width);
    register_global_accessor(context, "innerHeight", window::inner_height);
    register_global_accessor(context, "outerWidth", window::inner_width);
    register_global_accessor(context, "outerHeight", window::inner_height);
    register_global_accessor(context, "devicePixelRatio", window::device_pixel_ratio);

    // Viewport scrolling
    register_global_accessor(context, "scrollX", window::scroll_x);
    register_global_accessor(context, "scrollY", window::scroll_y);
    register_global_accessor(context, "pageXOffset", window::scroll_x);
    register_global_accessor(context, "pageYOffset", window::scroll_y);
    register_global_fn(context, "scroll", 2, window::window_scroll_to);
    register_global_fn(context, "scrollTo", 2, window::window_scroll_to);
    register_global_fn(context, "scrollBy", 2, window::window_scroll_by);

    // The `CSS` namespace object. `CSS.escape` is defined in the JS bootstrap.
    let css_namespace = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(css::css_supports),
            js_string!("supports"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(css::css_register_property),
            js_string!("registerProperty"),
            1,
        )
        .build();
    register_global(context, "CSS", css_namespace.into());
}

fn parse_search_params(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    use boa_engine::object::builtins::JsArray;

    let input = args[0].to_string(context)?.to_std_string_lossy();
    let pairs = url::form_urlencoded::parse(input.as_bytes())
        .map(|(name, value)| {
            JsArray::from_iter(
                [
                    JsValue::from(JsString::from(name.as_ref())),
                    JsValue::from(JsString::from(value.as_ref())),
                ],
                context,
            )
            .into()
        })
        .collect::<Vec<JsValue>>();
    Ok(JsArray::from_iter(pairs, context).into())
}

/// `__blitz_navigator_info()`: the browser identity (see
/// `blitz_traits::identity`) and the embedder's languages, for `navigator`.
fn navigator_info(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    use blitz_traits::identity;
    use boa_engine::object::builtins::JsArray;
    let mut languages = crate::dom::dom_ctx(context)?.state.borrow().languages.clone();
    if languages.is_empty() {
        languages = vec!["en-US".into(), "en".into()];
    }
    let languages = JsArray::from_iter(languages.into_iter().map(|l| JsValue::from(JsString::from(l))), context);
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get()) as u32;
    let info = ObjectInitializer::new(context)
        .property(js_string!("userAgent"), JsString::from(identity::user_agent()), Attribute::all())
        .property(js_string!("platform"), JsString::from(identity::platform()), Attribute::all())
        .property(js_string!("hintsPlatform"), JsString::from(identity::client_hints_platform()), Attribute::all())
        .property(js_string!("chromium"), JsString::from(identity::CHROMIUM_VERSION), Attribute::all())
        .property(js_string!("cores"), cores, Attribute::all())
        .property(js_string!("languages"), languages, Attribute::all())
        .build();
    Ok(info.into())
}

fn register_global(context: &mut Context, name: &str, value: JsValue) {
    context
        .register_global_property(
            JsString::from(name),
            value,
            Attribute::WRITABLE.union(Attribute::CONFIGURABLE),
        )
        .expect("failed to register global");
}

fn register_global_accessor(
    context: &mut Context,
    name: &str,
    getter: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
) {
    use boa_engine::object::FunctionObjectBuilder;
    use boa_engine::property::{PropertyDescriptor, PropertyKey};

    let getter_fn =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(getter))
            .name(JsString::from(format!("get {name}")))
            .length(0)
            .build();
    context
        .global_object()
        .define_property_or_throw(
            PropertyKey::from(JsString::from(name)),
            PropertyDescriptor::builder()
                .get(getter_fn)
                .enumerable(false)
                .configurable(true)
                .build(),
            context,
        )
        .expect("failed to register global accessor");
}

fn register_global_fn(
    context: &mut Context,
    name: &str,
    length: usize,
    body: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
) {
    context
        .register_global_callable(
            JsString::from(name),
            length,
            NativeFunction::from_fn_ptr(body),
        )
        .expect("failed to register global function");
}
