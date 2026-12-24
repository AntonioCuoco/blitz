//! JavaScript execution on top of Blitz
//!
//! This crate implements a [`ScriptDocument`]: a wrapper around a [`BaseDocument`](blitz_dom::BaseDocument)
//! which can execute the JavaScript contained in (or referenced by) the document's `<script>` tags
//! using the [Boa](https://boajs.dev) JavaScript engine, and which exposes JavaScript DOM APIs
//! (`document`, elements, events, timers, etc) backed by `blitz-dom` to the scripts it runs.
//!
//! It is capable of running real-world JavaScript frameworks such as [Preact](https://preactjs.com/).
//!
//! ### Example
//!
//! ```rust
//! use blitz_vibey_script::ScriptDocument;
//! use blitz_dom::DocumentConfig;
//!
//! let mut doc = ScriptDocument::from_html(
//!     r#"
//!         <div id="root"></div>
//!         <script>
//!             const el = document.createElement("h1");
//!             el.textContent = "Hello from JS";
//!             document.getElementById("root").appendChild(el);
//!         </script>
//!     "#,
//!     DocumentConfig::default(),
//! );
//! doc.execute_scripts();
//! ```

#![allow(clippy::collapsible_if)]

mod animation_frames;
mod clock;
mod clone_depth;
mod compat;
mod detached;
mod document;
mod dom;
mod event_handler;
mod fetch;
mod importmap;
mod inner_text;
mod inserted_scripts;
mod interruption;
mod jobs;
mod memory;
mod network;
mod promise_rejections;
mod runtime;
mod state;
mod timers;
mod wrapped_trees;

pub use compat::{CompatEntry, CompatStatus, CompatUse, REGISTRY as COMPAT_REGISTRY};
pub use document::ScriptDocument;
pub use memory::MemoryCounts;
/// How the JavaScript heap knows the memory the process has in use: without it,
/// a script which drops big arrays or buffers can exhaust the memory with
/// garbage. To be called once, with a function which is very cheap.
pub use boa_engine::heap_pressure::set_memory_in_use_source;
pub use fetch::{DefaultScriptFetcher, FetchError, ScriptFetcher, document_may_load};
pub use inserted_scripts::ScriptReply;
pub use interruption::{InterruptHandle, InterruptedAt, ScriptInterruption};
pub use network::{HttpRequest, HttpResponse, NetworkReply, ScriptNetwork};
pub use state::{ConsoleLevel, ConsoleMessage};
