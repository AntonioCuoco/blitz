//! Native bindings for asynchronous networking (`fetch()` and
//! `XMLHttpRequest`, implemented in `bootstrap/network.js`) and delivery of
//! the responses.

use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue, js_string};
use url::Url;

use super::event_loop::call_from_engine;
use super::{ScriptRuntime, events::report_js_error};
use crate::dom::dom_ctx;
use crate::fetch::document_may_load;
use crate::network::{HttpRequest, NetworkReply};

impl ScriptRuntime {
    /// Deliver the responses answered by the network to JavaScript (through
    /// `__blitz_net_complete`). Returns `true` if any JavaScript was run.
    pub fn deliver_network_responses(&mut self) -> bool {
        let answered = {
            let state = self.ctx.state.borrow();
            let mut inbox = state.net_inbox.lock().unwrap();
            std::mem::take(&mut *inbox)
        };
        let mut ran = false;
        for (id, result) in answered {
            // Aborted requests are dropped
            if !self.ctx.state.borrow_mut().net_in_flight.remove(&id) {
                continue;
            }
            let args = match self.response_args(id, result) {
                Ok(args) => args,
                Err(error) => {
                    report_js_error(&self.ctx, &mut self.context, "network response", &error);
                    continue;
                }
            };
            let complete = self
                .context
                .global_object()
                .get(js_string!("__blitz_net_complete"), &mut self.context);
            let Some(complete) = complete
                .ok()
                .and_then(|value| value.as_object())
                .filter(|object| object.is_callable())
            else {
                continue;
            };
            // Each response is a task of its own: its promise reactions run
            // before the next response is delivered
            call_from_engine(
                &self.ctx,
                &mut self.context,
                &complete,
                &JsValue::undefined(),
                &args,
                "network response",
            );
            ran = true;
        }
        if ran {
            self.perform_microtask_checkpoint("network microtasks");
        }
        ran
    }

    /// The arguments of `__blitz_net_complete`: `(id, true, status,
    /// statusText, url, headers, body)` or `(id, false, message)`
    fn response_args(
        &mut self,
        id: u64,
        result: crate::network::NetResult,
    ) -> JsResult<Vec<JsValue>> {
        let context = &mut self.context;
        let id = JsValue::from(id as f64);
        Ok(match result {
            Ok(response) => {
                let headers = response.headers.into_iter().map(|(name, value)| {
                    JsValue::from(JsArray::from_iter(
                        [
                            JsString::from(name.to_ascii_lowercase()).into(),
                            JsString::from(value).into(),
                        ],
                        context,
                    ))
                });
                let headers = JsArray::from_iter(headers.collect::<Vec<_>>(), context);
                let body = JsArrayBuffer::from_byte_block(
                    AlignedVec::from_slice(0, &response.body),
                    context,
                )?;
                vec![
                    id,
                    JsValue::from(true),
                    JsValue::from(response.status),
                    JsString::from(response.status_text).into(),
                    JsString::from(response.url.as_str()).into(),
                    headers.into(),
                    body.into(),
                ]
            }
            Err(message) => vec![id, JsValue::from(false), JsString::from(message).into()],
        })
    }

    /// The number of network requests started and not yet answered or
    /// aborted: `fetch()`, `XMLHttpRequest` and inserted scripts' sources
    pub fn network_requests_in_flight(&self) -> usize {
        let state = self.ctx.state.borrow();
        state.net_in_flight.len() + state.inserted_scripts.downloads_in_flight()
    }
}

/// `__blitz_net_available()`: whether the embedder provided a network
pub(super) fn net_available(
    _: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    Ok(JsValue::from(ctx.state.borrow().network.is_some()))
}

/// `__blitz_net_start(method, url, headers, body)`: start a request on the
/// embedder's network. `headers` is an array of `[name, value]` pairs and
/// `body` an `ArrayBuffer` or `null`. Returns the request id; the response is
/// delivered later through `__blitz_net_complete`.
pub(super) fn net_start(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let arg = |index: usize| args.get(index).cloned().unwrap_or_default();

    let method = arg(0).to_string(context)?.to_std_string_lossy();
    let input = arg(1).to_string(context)?.to_std_string_lossy();

    let mut headers = Vec::new();
    if let Some(list) = arg(2).as_object() {
        let list = JsArray::from_object(list.clone())?;
        for index in 0..list.length(context)? {
            let Some(pair) = list.get(index, context)?.as_object() else {
                continue;
            };
            let pair = JsArray::from_object(pair.clone())?;
            let name = pair.get(0, context)?.to_string(context)?.to_std_string_lossy();
            let value = pair.get(1, context)?.to_string(context)?.to_std_string_lossy();
            headers.push((name.to_ascii_lowercase(), value));
        }
    }

    let body = match arg(3).as_object() {
        Some(buffer) => {
            let buffer = JsArrayBuffer::from_object(buffer.clone())?;
            Some(buffer.data().map(|data| data.to_vec()).unwrap_or_default())
        }
        None => None,
    };

    let (base_url, network, inbox, waker, id) = {
        let mut state = ctx.state.borrow_mut();
        let network = state
            .network
            .clone()
            .ok_or_else(|| JsNativeError::typ().with_message("the network is unavailable"))?;
        state.last_net_id += 1;
        let id = state.last_net_id;
        (
            state.base_url.clone(),
            network,
            state.net_inbox.clone(),
            state.net_waker.clone(),
            id,
        )
    };

    let url = match &base_url {
        Some(base) => base.join(&input),
        None => Url::parse(&input),
    }
    .map_err(|_| JsNativeError::typ().with_message(format!("Failed to parse URL from {input}")))?;
    if !document_may_load(base_url.as_ref(), &url) {
        return Err(JsNativeError::typ()
            .with_message(format!("Failed to fetch {url}: not allowed to load it from this document"))
            .into());
    }

    ctx.state.borrow_mut().net_in_flight.insert(id);
    let request = HttpRequest {
        method,
        url,
        headers,
        body,
    };
    network.start(request, NetworkReply::new(id, inbox, waker));
    Ok(JsValue::from(id as f64))
}

/// `__blitz_net_sync(method, url, headers, body)`: run a request and wait
/// for it (synchronous `XMLHttpRequest`). Returns `{status, statusText, url,
/// headers, body}`, `{error}`, or `undefined` if the network cannot block.
/// The URL must already be absolute; CORS is applied by the caller.
pub(super) fn net_sync(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let arg = |index: usize| args.get(index).cloned().unwrap_or_default();
    let method = arg(0).to_string(context)?.to_std_string_lossy();
    let input = arg(1).to_string(context)?.to_std_string_lossy();
    let mut headers = Vec::new();
    if let Some(list) = arg(2).as_object() {
        let list = JsArray::from_object(list.clone())?;
        for index in 0..list.length(context)? {
            let Some(pair) = list.get(index, context)?.as_object() else { continue };
            let pair = JsArray::from_object(pair.clone())?;
            let name = pair.get(0, context)?.to_string(context)?.to_std_string_lossy();
            let value = pair.get(1, context)?.to_string(context)?.to_std_string_lossy();
            headers.push((name.to_ascii_lowercase(), value));
        }
    }
    let body = match arg(3).as_object() {
        Some(buffer) => {
            let buffer = JsArrayBuffer::from_object(buffer.clone())?;
            Some(buffer.data().map(|data| data.to_vec()).unwrap_or_default())
        }
        None => None,
    };
    let (base_url, network) = {
        let state = ctx.state.borrow();
        (state.base_url.clone(), state.network.clone())
    };
    let Some(network) = network else { return Ok(JsValue::undefined()) };
    let url = Url::parse(&input).map_err(|_| JsNativeError::typ().with_message(format!("Failed to parse URL from {input}")))?;
    if !document_may_load(base_url.as_ref(), &url) {
        return Err(JsNativeError::typ()
            .with_message(format!("Failed to fetch {url}: not allowed to load it from this document"))
            .into());
    }
    let Some(result) = network.request_blocking(HttpRequest { method, url, headers, body }) else {
        return Ok(JsValue::undefined());
    };
    let out = boa_engine::object::ObjectInitializer::new(context).build();
    match result {
        Ok(response) => {
            let pairs: Vec<JsValue> = response
                .headers
                .into_iter()
                .map(|(name, value)| {
                    JsArray::from_iter([JsString::from(name.to_ascii_lowercase()).into(), JsString::from(value).into()], context).into()
                })
                .collect();
            let headers = JsArray::from_iter(pairs, context);
            let body = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &response.body), context)?;
            out.set(js_string!("status"), JsValue::from(response.status), false, context)?;
            out.set(js_string!("statusText"), JsString::from(response.status_text), false, context)?;
            out.set(js_string!("url"), JsString::from(response.url.as_str()), false, context)?;
            out.set(js_string!("headers"), headers, false, context)?;
            out.set(js_string!("body"), body, false, context)?;
        }
        Err(message) => {
            out.set(js_string!("error"), JsString::from(message), false, context)?;
        }
    }
    Ok(out.into())
}

/// `__blitz_net_abort(id)`: forget a request, so that its response is never
/// delivered
pub(super) fn net_abort(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = args.first().cloned().unwrap_or_default().to_number(context)?;
    if id.is_finite() && id >= 0.0 {
        ctx.state.borrow_mut().net_in_flight.remove(&(id as u64));
    }
    Ok(JsValue::undefined())
}
