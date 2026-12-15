//! JavaScript DOM API bindings backed by `blitz-dom`.
//!
//! The bindings are implemented as prototype objects built with Boa's native object
//! APIs. Each DOM node is represented by a single cached JS wrapper object (see
//! [`node_wrapper`]) whose native data is a [`NodeRef`] holding the `blitz-dom`
//! node id. Native functions look the document up via the [`DomCtx`] stored as
//! host-defined data on the Boa [`Context`].

pub(crate) mod document;
pub(crate) mod element;
pub(crate) mod event;
pub(crate) mod hyperlink;
pub(crate) mod node;
pub(crate) mod selection;
pub(crate) mod style;
pub(crate) mod stylesheet;

use blitz_dom::node::NodeData;
use blitz_dom::{LocalName, Namespace, NodeId, QualName};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::{PropertyDescriptor, PropertyKey};
use boa_engine::value::JsValue;
use boa_engine::{
    Context, Finalize, JsData, JsNativeError, JsResult, JsString, NativeFunction, Trace,
};

use crate::state::{DomCtx, DomProtos, ListenerMap};

/// Native data attached to DOM node wrapper objects (and to the style objects
/// of a node, which only use `node_id`)
#[derive(Trace, Finalize, JsData)]
pub(crate) struct NodeRef {
    #[unsafe_ignore_trace]
    pub node_id: NodeId,
    /// The node's `addEventListener` listeners, by event type. They live here
    /// and not in a table of the runtime so that the garbage collector traces
    /// them through the wrapper instead of treating them as roots: a listener
    /// which closes over its own node must not keep that node alive forever
    /// (Iris B3, step 3). Only the cached wrapper of
    /// [`RuntimeState::node_wrappers`](crate::state::RuntimeState::node_wrappers)
    /// has entries here.
    pub listeners: ListenerMap,
    /// The anchor of the wrapper's detached tree while the JavaScript heap is
    /// collected (see [`crate::wrapped_trees`]): it holds every wrapper of the
    /// tree, so that the tree's wrappers live or die together. `None` the rest
    /// of the time.
    pub anchor: Option<JsObject>,
}

impl NodeRef {
    /// The native data of a new wrapper for `node_id`, without listeners
    pub(crate) fn new(node_id: NodeId) -> Self {
        Self {
            node_id,
            listeners: ListenerMap::new(),
            anchor: None,
        }
    }
}

/// Set (or clear, with `None`) the anchor of a node wrapper. Does nothing if
/// `wrapper` is not a node wrapper.
pub(crate) fn set_node_anchor(wrapper: &JsObject, anchor: Option<JsObject>) {
    if let Some(mut node_ref) = wrapper.downcast_mut::<NodeRef>() {
        node_ref.anchor = anchor;
    }
}

/// Run `edit` on the listeners kept in a node wrapper (`None` if `wrapper` is
/// not a node wrapper).
///
/// The wrapper stays borrowed while `edit` runs: `edit` must not run
/// JavaScript.
pub(crate) fn edit_node_listeners<R>(
    wrapper: &JsObject,
    edit: impl FnOnce(&mut ListenerMap) -> R,
) -> Option<R> {
    let mut node_ref = wrapper.downcast_mut::<NodeRef>()?;
    Some(edit(&mut node_ref.listeners))
}

/// Whether a node wrapper holds at least one listener
pub(crate) fn has_node_listeners(wrapper: &JsObject) -> bool {
    wrapper
        .downcast_ref::<NodeRef>()
        .is_some_and(|node_ref| node_ref.listeners.values().any(|list| !list.is_empty()))
}

/// Fetch the [`DomCtx`] from the Boa context's host-defined data
pub(crate) fn dom_ctx(context: &mut Context) -> JsResult<DomCtx> {
    context.get_data::<DomCtx>().cloned().ok_or_else(|| {
        JsNativeError::typ()
            .with_message("DOM context missing")
            .into()
    })
}

/// Extract the node id from a JS DOM node wrapper
pub(crate) fn node_id_of_value(value: &JsValue) -> Option<NodeId> {
    value.as_object().and_then(|obj| {
        obj.downcast_ref::<NodeRef>()
            .map(|node_ref| node_ref.node_id)
    })
}

/// Extract the node id from the `this` value of a native function
pub(crate) fn this_node_id(this: &JsValue) -> JsResult<NodeId> {
    node_id_of_value(this).ok_or_else(|| {
        JsNativeError::typ()
            .with_message("`this` is not a DOM node")
            .into()
    })
}

/// Get (or create) the unique JS wrapper object for a DOM node.
///
/// Wrappers are cached in [`RuntimeState::node_wrappers`](crate::state::RuntimeState::node_wrappers)
/// so that object identity (`===`) and expando properties behave as scripts expect.
pub(crate) fn node_wrapper(ctx: &DomCtx, node_id: NodeId, context: &mut Context) -> JsObject {
    if let Some(wrapper) = ctx.state.borrow().node_wrappers.get(&node_id) {
        return wrapper.clone();
    }

    let (proto, is_body) = {
        let doc = ctx.doc.borrow();
        let state = ctx.state.borrow();
        let protos = state.protos();
        let node_data = doc.get_node(node_id).map(|node| &node.data);
        let proto = match node_data {
            Some(NodeData::Document(_)) => protos.document.clone(),
            Some(NodeData::Element(_)) | Some(NodeData::AnonymousBlock(_)) => {
                protos.element.clone()
            }
            Some(NodeData::Text(_)) | Some(NodeData::Comment { .. }) => {
                protos.character_data.clone()
            }
            None => protos.node.clone(),
        };
        let is_body = matches!(
            node_data,
            Some(NodeData::Element(element))
                if element.name.local == blitz_dom::local_name!("body")
                    || element.name.local == blitz_dom::local_name!("frameset")
        );
        (proto, is_body)
    };

    let wrapper = JsObject::from_proto_and_data(Some(proto), NodeRef::new(node_id));
    if is_body {
        define_window_forwarding_handlers(&wrapper, context);
    }
    ctx.state
        .borrow_mut()
        .node_wrappers
        .insert(node_id, wrapper.clone());
    wrapper
}

/// Event handler IDL attributes on `<body>` / `<frameset>` elements that are
/// aliases for the corresponding window event handlers, per the HTML spec
/// ("window-reflecting body element event handler set" plus the
/// `WindowEventHandlers` mixin).
const WINDOW_REFLECTING_BODY_EVENTS: &[&str] = &[
    "afterprint",
    "beforeprint",
    "beforeunload",
    "blur",
    "error",
    "focus",
    "hashchange",
    "languagechange",
    "load",
    "message",
    "messageerror",
    "offline",
    "online",
    "pagehide",
    "pageshow",
    "popstate",
    "rejectionhandled",
    "resize",
    "scroll",
    "storage",
    "unhandledrejection",
    "unload",
];

/// Define `on<event>` accessors on a `<body>` / `<frameset>` wrapper that
/// forward gets and sets to the window's corresponding handler.
fn define_window_forwarding_handlers(wrapper: &JsObject, context: &mut Context) {
    for name in WINDOW_REFLECTING_BODY_EVENTS {
        let prop = format!("on{name}");
        let getter = FunctionObjectBuilder::new(
            context.realm(),
            NativeFunction::from_copy_closure(move |_this, _args, context| {
                context
                    .global_object()
                    .get(JsString::from(format!("on{name}")), context)
            }),
        )
        .name(JsString::from(format!("get {prop}")))
        .length(0)
        .build();
        let setter = FunctionObjectBuilder::new(
            context.realm(),
            NativeFunction::from_copy_closure(move |_this, args, context| {
                let value = args.first().cloned().unwrap_or_default();
                context.global_object().set(
                    JsString::from(format!("on{name}")),
                    value,
                    false,
                    context,
                )?;
                Ok(JsValue::undefined())
            }),
        )
        .name(JsString::from(format!("set {prop}")))
        .length(1)
        .build();
        wrapper
            .define_property_or_throw(
                PropertyKey::from(JsString::from(prop)),
                PropertyDescriptor::builder()
                    .get(getter)
                    .set(setter)
                    .enumerable(false)
                    .configurable(true)
                    .build(),
                context,
            )
            .expect("failed to define body event handler accessor");
    }
}

/// Convert an optional node id to a JS value (wrapper object or `null`)
pub(crate) fn node_or_null(
    ctx: &DomCtx,
    node_id: Option<NodeId>,
    context: &mut Context,
) -> JsValue {
    match node_id {
        Some(node_id) => node_wrapper(ctx, node_id, context).into(),
        None => JsValue::null(),
    }
}

/// Construct an HTML `QualName` from a string
pub(crate) fn qual_name(local: &str) -> QualName {
    QualName::new(None, markup5ever::ns!(html), LocalName::from(local))
}

/// Construct a `QualName` in the given namespace from a string
pub(crate) fn qual_name_ns(local: &str, ns: &str) -> QualName {
    QualName::new(None, Namespace::from(ns), LocalName::from(local))
}

pub(crate) fn js_str(s: &str) -> JsValue {
    JsString::from(s).into()
}

/// Convert a JS value to a Rust `String` (via ECMAScript `ToString`)
pub(crate) fn to_rust_string(value: &JsValue, context: &mut Context) -> JsResult<String> {
    Ok(value.to_string(context)?.to_std_string_lossy())
}

pub(crate) type NativeFnPtr = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

/// Define a method on a prototype object
/// A DOM native that, when called on something that is not a DOM node, says
/// which function it was and what it was called on, like browsers do
/// ("Failed to execute 'querySelector' on 'Element'"). Boa's message alone
/// ("`this` is not a DOM node") does not tell where to look in a large page.
fn named_native(name: &str, body: NativeFnPtr) -> NativeFunction {
    // DOM member names are a fixed set, registered once per runtime.
    let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
    NativeFunction::from_copy_closure(move |this, args, context| {
        body(this, args, context).map_err(|error| {
            let not_a_node = error
                .as_native()
                .is_some_and(|native| native.message() == "`this` is not a DOM node");
            if !not_a_node {
                return error;
            }
            let what = describe_receiver(this, context);
            JsNativeError::typ()
                .with_message(format!("Failed to execute '{name}': `this` is not a DOM node (it is {what})"))
                .into()
        })
    })
}

/// What a non-node `this` is, for error messages (without running page code).
fn describe_receiver(this: &JsValue, context: &mut Context) -> String {
    match this.as_object() {
        None => this.type_of().to_string(),
        Some(object) if object.is::<boa_engine::builtins::proxy::Proxy>() => {
            "a Proxy (e.g. a framework's reactive wrapper around an element)".to_string()
        }
        Some(object) if object.is_callable() => "a function".to_string(),
        Some(object) => {
            // The class it belongs to (e.g. a custom element's prototype).
            let class = object
                .get(boa_engine::js_string!("constructor"), context)
                .ok()
                .and_then(|c| c.as_object())
                .and_then(|c| c.get(boa_engine::js_string!("name"), context).ok())
                .and_then(|n| n.as_string().map(|s| s.to_std_string_lossy()))
                .filter(|n| !n.is_empty());
            match class {
                Some(class) => format!("an object of class {class} that is not a node, such as its prototype"),
                None => "an object that is not a node".to_string(),
            }
        }
    }
}

pub(crate) fn define_method(
    obj: &JsObject,
    name: &str,
    length: usize,
    body: NativeFnPtr,
    context: &mut Context,
) {
    let function = FunctionObjectBuilder::new(context.realm(), named_native(name, body))
        .name(JsString::from(name))
        .length(length)
        .build();
    obj.define_property_or_throw(
        PropertyKey::from(JsString::from(name)),
        PropertyDescriptor::builder()
            .value(function)
            .writable(true)
            .enumerable(false)
            .configurable(true)
            .build(),
        context,
    )
    .expect("failed to define DOM method");
}

/// Define an accessor (getter/setter pair) on a prototype object
pub(crate) fn define_accessor(
    obj: &JsObject,
    name: &str,
    getter: Option<NativeFnPtr>,
    setter: Option<NativeFnPtr>,
    context: &mut Context,
) {
    let getter = getter.map(|g| {
        FunctionObjectBuilder::new(context.realm(), named_native(name, g))
            .name(JsString::from(format!("get {name}")))
            .length(0)
            .build()
    });
    let setter = setter.map(|s| {
        FunctionObjectBuilder::new(context.realm(), named_native(name, s))
            .name(JsString::from(format!("set {name}")))
            .length(1)
            .build()
    });
    let mut builder = PropertyDescriptor::builder()
        .enumerable(false)
        .configurable(true);
    if let Some(getter) = getter {
        builder = builder.get(getter);
    }
    if let Some(setter) = setter {
        builder = builder.set(setter);
    }
    // The page may have made the property non-configurable (or frozen the
    // object) first: then the definition fails, and like in browsers the page
    // keeps its own property. It must never stop the engine.
    let _ = obj.define_property_or_throw(
        PropertyKey::from(JsString::from(name)),
        builder.build(),
        context,
    );
}

/// Define a plain data property. If the page made the property
/// non-configurable or froze the object, nothing happens (see
/// [`define_accessor`]): `window.event` on icloud.com used to stop the engine.
pub(crate) fn define_value(obj: &JsObject, name: &str, value: JsValue, context: &mut Context) {
    let _ = obj.define_property_or_throw(
        PropertyKey::from(JsString::from(name)),
        PropertyDescriptor::builder()
            .value(value)
            .writable(true)
            .enumerable(false)
            .configurable(true)
            .build(),
        context,
    );
}

/// Event types for which `on<event>` IDL-style properties are defined on the
/// node prototype. Frameworks (e.g. Preact) use `'onclick' in dom` checks to
/// infer the correct casing of event names, so these need to be present.
pub(crate) const ON_EVENT_TYPES: &[&str] = &[
    "click",
    "dblclick",
    "contextmenu",
    "mousedown",
    "mouseup",
    "mousemove",
    "mouseenter",
    "mouseleave",
    "mouseover",
    "mouseout",
    "pointerdown",
    "pointerup",
    "pointermove",
    "pointercancel",
    "pointerenter",
    "pointerleave",
    "pointerover",
    "pointerout",
    "touchstart",
    "touchmove",
    "touchend",
    "touchcancel",
    "keydown",
    "keyup",
    "keypress",
    "input",
    "change",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "submit",
    "scroll",
    "scrollend",
    "wheel",
    "load",
];

/// Initialise the DOM prototype objects and store them in the runtime state
pub(crate) fn init_protos(ctx: &DomCtx, context: &mut Context) {
    let object_proto = context.intrinsics().constructors().object().prototype();

    let node_proto = JsObject::with_object_proto(context.intrinsics());
    node::init_node_proto(&node_proto, context);

    // `on<event>` IDL-style properties (default null)
    for event_type in ON_EVENT_TYPES {
        define_value(
            &node_proto,
            &format!("on{event_type}"),
            JsValue::null(),
            context,
        );
    }

    let element_proto = JsObject::with_object_proto(context.intrinsics());
    element_proto.set_prototype(Some(node_proto.clone()));
    element::init_element_proto(&element_proto, context);
    hyperlink::init_hyperlink_accessors(&element_proto, context);

    let character_data_proto = JsObject::with_object_proto(context.intrinsics());
    character_data_proto.set_prototype(Some(node_proto.clone()));
    node::init_character_data_proto(&character_data_proto, context);

    let document_proto = JsObject::with_object_proto(context.intrinsics());
    document_proto.set_prototype(Some(node_proto.clone()));
    document::init_document_proto(&document_proto, context);

    let event_proto = JsObject::with_object_proto(context.intrinsics());
    event::init_event_proto(&event_proto, context);

    let style_proto = JsObject::with_object_proto(context.intrinsics());
    style::init_style_proto(&style_proto, context);

    let computed_style_proto = JsObject::with_object_proto(context.intrinsics());
    style::init_computed_style_proto(&computed_style_proto, context);

    let _ = object_proto;

    ctx.state.borrow_mut().protos = Some(DomProtos {
        node: node_proto,
        element: element_proto,
        character_data: character_data_proto,
        document: document_proto,
        event: event_proto,
        style: style_proto,
        computed_style: computed_style_proto,
    });
}

/// Collect the descendants of `root_id` (excluding `root_id` itself, in document
/// order) whose element data matches `filter`.
pub(crate) fn collect_matching_descendants(
    doc: &blitz_dom::BaseDocument,
    root_id: NodeId,
    filter: impl Fn(&blitz_dom::ElementData) -> bool,
) -> Vec<NodeId> {
    let mut matches = Vec::new();
    let mut stack: Vec<NodeId> = doc
        .get_node(root_id)
        .map(|root| root.children.iter().rev().copied().collect())
        .unwrap_or_default();
    while let Some(node_id) = stack.pop() {
        let Some(node) = doc.get_node(node_id) else {
            continue;
        };
        if let Some(element) = node.element_data() {
            if filter(element) {
                matches.push(node_id);
            }
        }
        stack.extend(node.children.iter().rev().copied());
    }
    matches
}

/// `getElementsByClassName` filter: the element's `class` attribute must contain
/// every (whitespace-separated) class in `class_names`
pub(crate) fn matches_class_names(element: &blitz_dom::ElementData, class_names: &[&str]) -> bool {
    let class_attr = element.attr(blitz_dom::local_name!("class")).unwrap_or("");
    class_names
        .iter()
        .all(|name| class_attr.split_whitespace().any(|class| class == *name))
}

/// Construct a `DOMException` error (e.g. name = `"SyntaxError"`) as an instance
/// of the global `DOMException` interface defined in the runtime bootstrap, so
/// that `instanceof`/`constructor` checks (as performed by testharness.js'
/// `assert_throws_dom`) pass. Falls back to a native `TypeError` if the global
/// is missing.
pub(crate) fn dom_exception(
    context: &mut Context,
    name: &str,
    message: &str,
) -> boa_engine::JsError {
    let constructor = context
        .global_object()
        .get(boa_engine::js_string!("DOMException"), context)
        .ok()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_constructor());
    if let Some(constructor) = constructor {
        if let Ok(exception) =
            constructor.construct(&[js_str(message), js_str(name)], None, context)
        {
            return boa_engine::JsError::from_opaque(exception.into());
        }
    }
    JsNativeError::typ()
        .with_message(format!("{name}: {message}"))
        .into()
}

/// Call a global JS helper function (defined by the runtime bootstrap script)
/// with `this` set to `undefined`. Returns `undefined` if the helper is missing.
pub(crate) fn call_js_helper(
    name: &str,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let helper = context.global_object().get(JsString::from(name), context)?;
    match helper.as_object().filter(|obj| obj.is_callable()) {
        Some(helper) => helper.call(&JsValue::undefined(), args, context),
        None => Ok(JsValue::undefined()),
    }
}

/// Wrap a native `CSSStyleDeclaration` object in the JS `Proxy` (defined by the
/// runtime bootstrap script) which maps camelCase property access
/// (e.g. `style.gridTemplateColumns`) to `getPropertyValue`/`setProperty` calls.
pub(crate) fn wrap_style_object(obj: JsObject, context: &mut Context) -> JsValue {
    let wrapper = context
        .global_object()
        .get(boa_engine::js_string!("__blitz_wrap_style"), context)
        .ok()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable());
    if let Some(wrapper) = wrapper {
        if let Ok(wrapped) = wrapper.call(&JsValue::undefined(), &[obj.clone().into()], context) {
            return wrapped;
        }
    }
    obj.into()
}
