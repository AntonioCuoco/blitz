//! Asynchronous HTTP for `fetch()` and `XMLHttpRequest`.
//!
//! The embedder provides a [`ScriptNetwork`] (see
//! [`ScriptDocument::with_network`](crate::ScriptDocument::with_network)).
//! Requests are started from JavaScript; the network answers through a
//! [`NetworkReply`], from any thread, and the response is delivered to
//! JavaScript the next time the document is polled.

use std::sync::{Arc, Mutex};
use std::task::Waker;

use url::Url;

/// A request made by `fetch()` or `XMLHttpRequest`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// The request method, e.g. `GET` or `POST`
    pub method: String,
    pub url: Url,
    /// Header names are lowercase. Forbidden headers (`Cookie`, `Host`, ...)
    /// have already been removed; `Origin` is set for cross-origin requests.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// The response to an [`HttpRequest`]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// The final URL, after redirects
    pub url: Url,
    pub status: u16,
    pub status_text: String,
    /// Header names should be lowercase
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The network used by `fetch()` and `XMLHttpRequest`.
pub trait ScriptNetwork: 'static {
    /// Start `request`. Answer through `reply` when the response (or a
    /// network error) is known: from any thread, now or later. Dropping
    /// `reply` without answering reports a network error.
    fn start(&self, request: HttpRequest, reply: NetworkReply);

    /// Run `request` and wait for the response, for synchronous
    /// `XMLHttpRequest` (`open(method, url, false)`), which blocks the page
    /// like it does in browsers. `None` if this network cannot block; then
    /// synchronous requests only support GET and HEAD, through the
    /// document's [`ScriptFetcher`](crate::ScriptFetcher).
    fn request_blocking(&self, request: HttpRequest) -> Option<Result<HttpResponse, String>> {
        let _ = request;
        None
    }
}

pub(crate) type NetResult = Result<HttpResponse, String>;
pub(crate) type NetInbox = Arc<Mutex<Vec<(u64, NetResult)>>>;
pub(crate) type SharedWaker = Arc<Mutex<Option<Waker>>>;

/// Where a [`ScriptNetwork`] sends the outcome of a request
pub struct NetworkReply {
    id: u64,
    inbox: NetInbox,
    waker: SharedWaker,
    sent: bool,
}

impl NetworkReply {
    pub(crate) fn new(id: u64, inbox: NetInbox, waker: SharedWaker) -> Self {
        Self {
            id,
            inbox,
            waker,
            sent: false,
        }
    }

    /// Deliver the response, or a network error described by the message
    pub fn send(mut self, result: Result<HttpResponse, String>) {
        self.deliver(result);
    }

    fn deliver(&mut self, result: NetResult) {
        if self.sent {
            return;
        }
        self.sent = true;
        if let Ok(mut inbox) = self.inbox.lock() {
            inbox.push((self.id, result));
        }
        let waker = self.waker.lock().ok().and_then(|waker| waker.clone());
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for NetworkReply {
    fn drop(&mut self) {
        self.deliver(Err("the request was dropped".to_string()));
    }
}
