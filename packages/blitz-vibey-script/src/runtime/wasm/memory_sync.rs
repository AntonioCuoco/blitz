//! Copying memories between wasm and JavaScript.
//!
//! Boa's `ArrayBuffer` cannot point into wasmi's memory, so each memory that
//! JavaScript has looked at (`memory.buffer`) is copied across whenever
//! execution crosses between JS and wasm: JS → wasm before a call, wasm → JS
//! after it (and around calls from wasm into JS imports). Results are the
//! same as sharing; it costs a copy per crossing.

use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer};
use boa_engine::{Context, JsResult, JsValue};
use wasmi::Memory;

use super::page::WasmPage;

/// wasm memories → the `ArrayBuffer`s JS holds (a new one if the size
/// changed; the old one is detached, as after `grow` in browsers)
pub(super) fn sync_to_js(page: &WasmPage, context: &mut Context) -> JsResult<()> {
    for group in page.all_groups() {
        let entries: Vec<(usize, Memory, JsArrayBuffer)> = group
            .handles
            .borrow()
            .memories
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| entry.buffer.clone().map(|buffer| (i, entry.memory, buffer)))
            .collect();
        for (i, memory, buffer) in entries {
            let data = page.with_store(&group, |store| memory.data(&store).to_vec())?;
            if buffer.byte_length() == data.len() {
                if let Some(mut target) = buffer.data_mut() {
                    target.copy_from_slice(&data);
                    continue;
                }
            }
            let _ = buffer.detach(&JsValue::undefined());
            let fresh = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &data), context)?;
            if let Some(entry) = group.handles.borrow_mut().memories.get_mut(i) {
                entry.buffer = Some(fresh);
            }
        }
    }
    Ok(())
}

/// The `ArrayBuffer`s JS holds → wasm memories
pub(super) fn sync_from_js(page: &WasmPage) -> JsResult<()> {
    for group in page.all_groups() {
        let entries: Vec<(Memory, JsArrayBuffer)> = group
            .handles
            .borrow()
            .memories
            .iter()
            .filter_map(|entry| entry.buffer.clone().map(|buffer| (entry.memory, buffer)))
            .collect();
        for (memory, buffer) in entries {
            let Some(source) = buffer.data().map(|d| d.to_vec()) else { continue };
            page.with_store(&group, |store| {
                let target = memory.data_mut(store);
                if target.len() == source.len() {
                    target.copy_from_slice(&source);
                }
            })?;
        }
    }
    Ok(())
}
