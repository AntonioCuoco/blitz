//! The `<script>` elements inserted by script that wait for their source or
//! for their turn (Iris B4, step 5; see `Event loop.md` in Iris).
//!
//! The HTML standard keeps two collections of them: the "list of scripts that
//! will execute in order as soon as possible" (inserted scripts that are not
//! async: each runs once it and all those before it have their source) and
//! the "set of scripts that will execute as soon as possible" (async ones,
//! which run as soon as their own source arrives). Both run each script as a
//! task of its own. External sources are fetched without blocking the page:
//! the fetcher answers through a [`ScriptReply`], from any thread, and the
//! answer is taken in by the next poll.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use blitz_dom::NodeId;
use url::Url;

use crate::fetch::FetchError;
use crate::network::SharedWaker;

/// The most inserted scripts that may wait at once (downloading or waiting
/// for their turn). A page that inserts more gets an `error` event for the
/// extra ones, instead of an unbounded queue.
pub(crate) const MAX_WAITING_INSERTED_SCRIPTS: usize = 4096;

/// The answers of the fetcher: download id and source, or why it failed
pub(crate) type ScriptInbox = Arc<Mutex<Vec<(u64, Result<String, String>)>>>;

/// Where a [`ScriptFetcher`](crate::ScriptFetcher) sends the source of a
/// script it fetches without blocking (see
/// [`ScriptFetcher::start_fetch`](crate::ScriptFetcher::start_fetch)).
/// Dropping it without answering counts as a failed fetch.
pub struct ScriptReply {
    download_id: u64,
    inbox: ScriptInbox,
    waker: SharedWaker,
    sent: bool,
}

impl ScriptReply {
    pub(crate) fn new(download_id: u64, inbox: ScriptInbox, waker: SharedWaker) -> Self {
        Self {
            download_id,
            inbox,
            waker,
            sent: false,
        }
    }

    /// Deliver the source of the script, or the reason it could not be fetched
    pub fn send(mut self, result: Result<String, FetchError>) {
        self.deliver(result.map_err(|error| error.to_string()));
    }

    fn deliver(&mut self, result: Result<String, String>) {
        if self.sent {
            return;
        }
        self.sent = true;
        if let Ok(mut inbox) = self.inbox.lock() {
            inbox.push((self.download_id, result));
        }
        let waker = self.waker.lock().ok().and_then(|waker| waker.clone());
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for ScriptReply {
    fn drop(&mut self) {
        self.deliver(Err("the script download was dropped".to_string()));
    }
}

/// What an inserted script holds
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreparedKind {
    Classic,
    Module,
    /// `<script type="importmap">`
    ImportMap,
}

/// Which of the standard's two collections a script waits in
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExecutionOrder {
    /// The "list of scripts that will execute in order as soon as possible"
    InOrder,
    /// The "set of scripts that will execute as soon as possible"
    AsSoonAsPossible,
}

/// An inserted script that was prepared and has not run yet
#[derive(Debug)]
pub(crate) struct PreparedScript {
    pub node: NodeId,
    pub kind: PreparedKind,
    /// The URL of an external script's source
    pub url: Option<Url>,
    /// The source, or why there is none (the script then gets an `error`
    /// event); `None` while it downloads
    pub source: Option<Result<String, String>>,
}

/// The inserted scripts waiting for their source or for their turn
#[derive(Default)]
pub(crate) struct InsertedScripts {
    last_download_id: u64,
    /// The downloads started and not answered yet, with their script
    downloading: HashMap<u64, NodeId>,
    /// The scripts that run in insertion order, the first one first
    in_order: VecDeque<PreparedScript>,
    /// The scripts that run when their source arrives, while it downloads
    waiting_as_soon_as_possible: HashMap<NodeId, PreparedScript>,
    /// The scripts whose turn has come, in the order they run
    ready: VecDeque<PreparedScript>,
    /// The scripts written by `document.write`, which run before the next
    /// parser script, in the order they were written
    parser_blocking: VecDeque<PreparedScript>,
    /// Where the fetcher answers
    pub inbox: ScriptInbox,
}

impl InsertedScripts {
    /// Whether no more scripts may wait (see [`MAX_WAITING_INSERTED_SCRIPTS`])
    pub fn is_full(&self) -> bool {
        self.waiting_count() >= MAX_WAITING_INSERTED_SCRIPTS
    }

    fn waiting_count(&self) -> usize {
        self.in_order.len() + self.waiting_as_soon_as_possible.len() + self.ready.len() + self.parser_blocking.len()
    }

    /// Add a script written by `document.write`, with its source
    pub fn add_parser_blocking(&mut self, script: PreparedScript) {
        self.parser_blocking.push_back(script);
    }

    /// The next script written by `document.write`
    pub fn take_parser_blocking(&mut self) -> Option<PreparedScript> {
        self.parser_blocking.pop_front()
    }

    /// Note that the source of `node` is being downloaded. Returns the id
    /// its [`ScriptReply`] answers with.
    pub fn start_download(&mut self, node: NodeId) -> u64 {
        self.last_download_id += 1;
        self.downloading.insert(self.last_download_id, node);
        self.last_download_id
    }

    /// Add a prepared script; `script.source` is `None` if its download was
    /// started with [`Self::start_download`].
    pub fn add(&mut self, script: PreparedScript, order: ExecutionOrder) {
        match order {
            ExecutionOrder::InOrder => {
                self.in_order.push_back(script);
                self.promote_in_order_scripts();
            }
            ExecutionOrder::AsSoonAsPossible if script.source.is_some() => self.ready.push_back(script),
            ExecutionOrder::AsSoonAsPossible => {
                self.waiting_as_soon_as_possible.insert(script.node, script);
            }
        }
    }

    /// Take in the answers of the fetcher that arrived since the last call
    pub fn receive_downloads(&mut self) {
        let answers = match self.inbox.lock() {
            Ok(mut inbox) => std::mem::take(&mut *inbox),
            Err(_) => return,
        };
        for (download_id, result) in answers {
            self.receive(download_id, result);
        }
    }

    fn receive(&mut self, download_id: u64, result: Result<String, String>) {
        let Some(node) = self.downloading.remove(&download_id) else {
            return;
        };
        if let Some(mut script) = self.waiting_as_soon_as_possible.remove(&node) {
            script.source = Some(source_of(&script, result));
            self.ready.push_back(script);
            return;
        }
        if let Some(script) = self.in_order.iter_mut().find(|script| script.node == node && script.source.is_none()) {
            script.source = Some(source_of(script, result));
            self.promote_in_order_scripts();
        }
    }

    /// Move to [`Self::ready`] the first scripts of the in-order list that
    /// have their source: a script never passes one inserted before it.
    fn promote_in_order_scripts(&mut self) {
        while self.in_order.front().is_some_and(|script| script.source.is_some()) {
            if let Some(script) = self.in_order.pop_front() {
                self.ready.push_back(script);
            }
        }
    }

    /// The next script whose turn has come
    pub fn take_ready(&mut self) -> Option<PreparedScript> {
        self.ready.pop_front()
    }

    /// Whether a script can run now, or an answer waits to be taken in
    pub fn has_work_now(&self) -> bool {
        !self.ready.is_empty()
            || !self.parser_blocking.is_empty()
            || self.inbox.lock().is_ok_and(|inbox| !inbox.is_empty())
    }

    /// Whether no inserted script waits at all: then the document's `load`
    /// event may fire (fetching a script delays it, as in browsers)
    pub fn is_empty(&self) -> bool {
        self.waiting_count() == 0
    }

    /// The downloads started and not answered yet
    pub fn downloads_in_flight(&self) -> usize {
        self.downloading.len()
    }

    /// The script elements waiting here, which must stay alive until they run
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.in_order
            .iter()
            .chain(self.ready.iter())
            .chain(self.parser_blocking.iter())
            .map(|script| script.node)
            .chain(self.waiting_as_soon_as_possible.keys().copied())
    }
}

/// The source a download gave `script`, with the script's URL in the error
fn source_of(script: &PreparedScript, result: Result<String, String>) -> Result<String, String> {
    result.map_err(|error| match &script.url {
        Some(url) => format!("failed to fetch script {url}: {error}"),
        None => format!("failed to fetch script: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(number: u64) -> NodeId {
        NodeId::from_u64(number)
    }

    fn downloading(node: NodeId) -> PreparedScript {
        PreparedScript {
            node,
            kind: PreparedKind::Classic,
            url: None,
            source: None,
        }
    }

    fn inline(node: NodeId) -> PreparedScript {
        PreparedScript {
            source: Some(Ok(format!("script {}", node.as_u64()))),
            ..downloading(node)
        }
    }

    fn ready_nodes(scripts: &mut InsertedScripts) -> Vec<NodeId> {
        std::iter::from_fn(|| scripts.take_ready()).map(|script| script.node).collect()
    }

    #[test]
    fn in_order_scripts_wait_for_those_inserted_before_them() {
        let mut scripts = InsertedScripts::default();
        let first = scripts.start_download(node(1));
        scripts.add(downloading(node(1)), ExecutionOrder::InOrder);
        let second = scripts.start_download(node(2));
        scripts.add(downloading(node(2)), ExecutionOrder::InOrder);
        scripts.receive(second, Ok("2".into()));
        assert!(ready_nodes(&mut scripts).is_empty());
        scripts.receive(first, Ok("1".into()));
        assert_eq!(ready_nodes(&mut scripts), [node(1), node(2)]);
        assert!(scripts.is_empty());
    }

    #[test]
    fn as_soon_as_possible_scripts_run_in_arrival_order() {
        let mut scripts = InsertedScripts::default();
        let first = scripts.start_download(node(1));
        scripts.add(downloading(node(1)), ExecutionOrder::AsSoonAsPossible);
        let second = scripts.start_download(node(2));
        scripts.add(downloading(node(2)), ExecutionOrder::AsSoonAsPossible);
        scripts.add(inline(node(3)), ExecutionOrder::AsSoonAsPossible);
        scripts.receive(second, Err("404".into()));
        scripts.receive(first, Ok("1".into()));
        assert_eq!(ready_nodes(&mut scripts), [node(3), node(2), node(1)]);
    }

    #[test]
    fn a_failed_download_keeps_its_place_in_order() {
        let mut scripts = InsertedScripts::default();
        let first = scripts.start_download(node(1));
        scripts.add(downloading(node(1)), ExecutionOrder::InOrder);
        scripts.add(inline(node(2)), ExecutionOrder::InOrder);
        scripts.receive(first, Err("refused".into()));
        let failed = scripts.take_ready().unwrap();
        assert_eq!((failed.node, failed.source), (node(1), Some(Err("failed to fetch script: refused".into()))));
        assert_eq!(ready_nodes(&mut scripts), [node(2)]);
    }

    #[test]
    fn unknown_and_repeated_answers_are_ignored() {
        let mut scripts = InsertedScripts::default();
        let id = scripts.start_download(node(1));
        scripts.add(downloading(node(1)), ExecutionOrder::AsSoonAsPossible);
        scripts.receive(id + 7, Ok("other".into()));
        assert!(ready_nodes(&mut scripts).is_empty());
        scripts.receive(id, Ok("1".into()));
        scripts.receive(id, Ok("again".into()));
        assert_eq!(ready_nodes(&mut scripts), [node(1)]);
        assert_eq!(scripts.downloads_in_flight(), 0);
    }

    #[test]
    fn answers_and_dropped_replies_arrive_through_the_inbox() {
        let mut scripts = InsertedScripts::default();
        let waker: SharedWaker = Arc::default();
        let sent = scripts.start_download(node(1));
        scripts.add(downloading(node(1)), ExecutionOrder::InOrder);
        let dropped = scripts.start_download(node(2));
        scripts.add(downloading(node(2)), ExecutionOrder::InOrder);
        assert!(!scripts.has_work_now());
        ScriptReply::new(sent, scripts.inbox.clone(), waker.clone()).send(Ok("1".into()));
        drop(ScriptReply::new(dropped, scripts.inbox.clone(), waker));
        assert!(scripts.has_work_now());
        scripts.receive_downloads();
        let sources: Vec<_> = std::iter::from_fn(|| scripts.take_ready()).map(|script| script.source).collect();
        assert_eq!(
            sources,
            [Some(Ok("1".to_string())), Some(Err("failed to fetch script: the script download was dropped".to_string()))]
        );
    }

    #[test]
    fn the_waiting_scripts_have_a_cap_and_stay_alive() {
        let mut scripts = InsertedScripts::default();
        for number in 0..MAX_WAITING_INSERTED_SCRIPTS as u64 {
            assert!(!scripts.is_full());
            scripts.start_download(node(number));
            scripts.add(downloading(node(number)), ExecutionOrder::AsSoonAsPossible);
        }
        assert!(scripts.is_full());
        assert_eq!(scripts.nodes().count(), MAX_WAITING_INSERTED_SCRIPTS);
    }
}
