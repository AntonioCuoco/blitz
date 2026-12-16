//! The WebAssembly state of one document: compiled modules, and **groups** of
//! wasm objects that live and die together (Iris B3, step 6; the design is in
//! Iris's "Memoria dei nodi.md").
//!
//! wasmi frees instances, memories, tables and globals only with their
//! `Store`, and only objects of the same store can be linked together. So:
//! - an instance that imports no memory, table or global gets a store of its
//!   own: its group;
//! - an instance that imports them from one group is made in that group;
//! - memories, tables and globals made by script (`new WebAssembly.Memory`…)
//!   go into the **page group**, which lives until the document is dropped,
//!   so that instances importing several of them (Emscripten makes its memory
//!   and table this way) can always be linked;
//! - functions of another group are imported through JavaScript, like any JS
//!   function, so they never tie two groups together.
//!
//! Each group has an **owner**, a hidden JavaScript object held by every JS
//! object of the group (the instance, its exports, memories, tables, globals
//! and function wrappers; see `bootstrap/wasm.js`). Rust only holds it
//! weakly: once the owner has been collected, nothing in JavaScript can reach
//! the group any more and [`WasmPage::free_dead`] drops its store. The owner
//! also holds the JS functions and `externref` values the group's code uses,
//! traced by the garbage collector: held by Rust, an imported function that
//! closes over its own instance would keep the group alive forever.
//!
//! Handles given to JavaScript are numbers holding the group id and an index
//! in the group ([`Handle`]). Group ids are never reused, so a handle of a
//! freed group finds nothing instead of another group's object.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use boa_engine::object::builtins::JsArrayBuffer;
use boa_engine::object::{JsObject, WeakJsObject};
use boa_engine::{Context, Finalize, JsData, JsError, JsNativeError, JsResult, JsValue, Trace};
use wasmi::{AsContextMut, Caller, Engine, Func, Global, Memory, Module, Store, StoreContextMut, Table};

/// How many bits of a handle hold the index inside its group
const INDEX_BITS: u32 = 24;

/// The most functions, memories, tables or globals one group can hand out
/// (each list on its own)
pub(super) const MAX_HANDLES_PER_GROUP: usize = 1 << INDEX_BITS;

/// The highest group id. Ids are never reused; with [`INDEX_BITS`] more bits a
/// handle stays below 2^53, exact in a JavaScript number.
const MAX_GROUP_ID: u32 = (1 << 28) - 1;

/// The most groups alive at once in a document
pub(super) const MAX_LIVE_GROUPS: usize = 100_000;

/// The most modules alive at once in a document
pub(super) const MAX_LIVE_MODULES: usize = 100_000;

/// The data of every store: the JS context, valid during a call from JS
pub(super) struct Host {
    pub(super) context: *mut Context,
}

/// A memory, and the `ArrayBuffer` JavaScript sees once it asked for it
pub(super) struct MemoryEntry {
    pub(super) memory: Memory,
    pub(super) buffer: Option<JsArrayBuffer>,
}

/// The wasm objects of a group handed out to JavaScript, by index
#[derive(Default)]
pub(super) struct GroupHandles {
    pub(super) funcs: Vec<Func>,
    pub(super) memories: Vec<MemoryEntry>,
    pub(super) tables: Vec<Table>,
    pub(super) globals: Vec<Global>,
}

/// The native data of a group's owner object (see the module docs)
#[derive(Trace, Finalize, JsData, Default)]
pub(super) struct GroupOwner {
    /// JS functions imported by the group's instances
    pub(super) js_funcs: Vec<JsObject>,
    /// Values held by the group's `externref`s
    pub(super) externs: Vec<JsValue>,
}

/// A group id (see the module docs)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct GroupId(u32);

/// One wasmi store and what it handed out to JavaScript
pub(super) struct Group {
    pub(super) id: GroupId,
    store: RefCell<Store<Host>>,
    pub(super) handles: RefCell<GroupHandles>,
    owner_weak: WeakJsObject,
    /// Only for the page group, which lives until the document is dropped
    _owner_strong: Option<JsObject>,
}

impl Group {
    /// The owner object, while JavaScript can reach the group
    pub(super) fn owner(&self) -> JsResult<JsObject> {
        self.owner_weak.upgrade().ok_or_else(|| {
            JsNativeError::typ()
                .with_message("this WebAssembly object was freed")
                .into()
        })
    }
}

/// A handle as JavaScript sees it: a group and an index in one of its lists
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Handle {
    pub(super) group: GroupId,
    pub(super) index: usize,
}

impl Handle {
    /// The number JavaScript gets
    pub(super) fn to_js(self) -> JsValue {
        let packed = (u64::from(self.group.0) << INDEX_BITS) | self.index as u64;
        JsValue::from(packed as f64)
    }

    /// The handle in a number from JavaScript: a whole number in range, or
    /// `None`
    pub(super) fn from_number(number: f64) -> Option<Self> {
        let in_range = number.is_finite() && number >= 0.0 && number.fract() == 0.0;
        let max = f64::from(MAX_GROUP_ID) * (1u64 << INDEX_BITS) as f64 + (MAX_HANDLES_PER_GROUP - 1) as f64;
        if !in_range || number > max {
            return None;
        }
        let packed = number as u64;
        Some(Self {
            group: GroupId(u32::try_from(packed >> INDEX_BITS).ok()?),
            index: (packed & (MAX_HANDLES_PER_GROUP as u64 - 1)) as usize,
        })
    }
}

/// A compiled module and the JS object that stands for it
struct LiveModule {
    module: Module,
    js_object: WeakJsObject,
}

/// How much WebAssembly a document holds (see [`WasmPage::counts`])
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WasmCounts {
    pub(crate) modules: usize,
    pub(crate) groups: usize,
    pub(crate) memories: usize,
    pub(crate) memory_bytes: usize,
}

/// The WebAssembly state of one document (see the module docs)
pub(crate) struct WasmPage {
    pub(super) engine: Engine,
    groups: RefCell<HashMap<GroupId, Rc<Group>>>,
    last_group_id: Cell<u32>,
    page_group: Cell<Option<GroupId>>,
    modules: RefCell<HashMap<u32, LiveModule>>,
    last_module_id: Cell<u32>,
    /// The `Caller`s of the host functions running now, innermost last: JS
    /// code they run, which may call wasm of the same group again, must use
    /// the store through them, since the call holds it
    callers: RefCell<Vec<(GroupId, *mut ())>>,
    /// A JS exception thrown by an import, to rethrow after the wasm call unwinds
    pub(super) pending_error: RefCell<Option<JsError>>,
}

impl Default for WasmPage {
    fn default() -> Self {
        Self {
            engine: Engine::default(),
            groups: RefCell::default(),
            last_group_id: Cell::new(0),
            page_group: Cell::new(None),
            modules: RefCell::default(),
            last_module_id: Cell::new(0),
            callers: RefCell::default(),
            pending_error: RefCell::default(),
        }
    }
}

/// The error for a handle that names nothing (made up by script, or of a
/// group that was freed)
fn unknown(what: &str) -> JsError {
    JsNativeError::typ().with_message(format!("not a {what}")).into()
}

impl WasmPage {
    /// A new group with a store of its own, and its owner object
    pub(super) fn new_group(&self) -> JsResult<(Rc<Group>, JsObject)> {
        self.new_group_with(false)
    }

    /// The page group (made on first use) and its owner
    pub(super) fn page_group(&self) -> JsResult<(Rc<Group>, JsObject)> {
        if let Some(group) = self.page_group.get().and_then(|id| self.groups.borrow().get(&id).cloned()) {
            let owner = group.owner()?;
            return Ok((group, owner));
        }
        let (group, owner) = self.new_group_with(true)?;
        self.page_group.set(Some(group.id));
        Ok((group, owner))
    }

    fn new_group_with(&self, lives_until_page_end: bool) -> JsResult<(Rc<Group>, JsObject)> {
        if self.groups.borrow().len() >= MAX_LIVE_GROUPS {
            return Err(JsNativeError::range()
                .with_message(format!("more than {MAX_LIVE_GROUPS} WebAssembly instances alive at once"))
                .into());
        }
        let id = self.last_group_id.get() + 1;
        if id > MAX_GROUP_ID {
            return Err(JsNativeError::range()
                .with_message("this page created too many WebAssembly instances")
                .into());
        }
        self.last_group_id.set(id);
        let owner = JsObject::from_proto_and_data(None, GroupOwner::default());
        let group = Rc::new(Group {
            id: GroupId(id),
            store: RefCell::new(Store::new(&self.engine, Host { context: std::ptr::null_mut() })),
            handles: RefCell::default(),
            owner_weak: owner.downgrade(),
            _owner_strong: lives_until_page_end.then(|| owner.clone()),
        });
        self.groups.borrow_mut().insert(group.id, group.clone());
        Ok((group, owner))
    }

    /// The group named by a handle
    pub(super) fn group(&self, id: GroupId) -> JsResult<Rc<Group>> {
        self.groups
            .borrow()
            .get(&id)
            .cloned()
            .ok_or_else(|| unknown("live WebAssembly object"))
    }

    /// Run `f` with the store of `group`: through the caller of a host
    /// function of the group running now, or directly
    pub(super) fn with_store<R>(
        &self,
        group: &Group,
        f: impl FnOnce(StoreContextMut<'_, Host>) -> R,
    ) -> JsResult<R> {
        let current = self
            .callers
            .borrow()
            .iter()
            .rev()
            .find(|(id, _)| *id == group.id)
            .map(|(_, caller)| *caller);
        if let Some(current) = current {
            // SICUREZZA: the pointer was pushed by `enter_host_call` for the
            // `Caller` of a host function of this group that is still on the
            // stack below us (it is popped before that function returns), and
            // only this thread runs this document's wasm.
            let caller = unsafe { &mut *(current as *mut Caller<'_, Host>) };
            return Ok(f(caller.as_context_mut()));
        }
        let mut store = group.store.try_borrow_mut().map_err(|_| {
            JsError::from(JsNativeError::error().with_message("WebAssembly store busy"))
        })?;
        Ok(f(store.as_context_mut()))
    }

    /// Note that a host function of `group` runs with `caller`, until
    /// [`leave_host_call`](Self::leave_host_call)
    pub(super) fn enter_host_call(&self, group: GroupId, caller: &mut Caller<'_, Host>) {
        let pointer = caller as *mut Caller<'_, Host> as *mut ();
        self.callers.borrow_mut().push((group, pointer));
    }

    pub(super) fn leave_host_call(&self) {
        self.callers.borrow_mut().pop();
    }

    /// Hand a function out to JavaScript
    pub(super) fn add_func(&self, group: &Group, func: Func) -> JsResult<Handle> {
        push_capped(&mut group.handles.borrow_mut().funcs, func, group.id, "function")
    }

    pub(super) fn add_memory(&self, group: &Group, memory: Memory) -> JsResult<Handle> {
        let entry = MemoryEntry { memory, buffer: None };
        push_capped(&mut group.handles.borrow_mut().memories, entry, group.id, "memory")
    }

    pub(super) fn add_table(&self, group: &Group, table: Table) -> JsResult<Handle> {
        push_capped(&mut group.handles.borrow_mut().tables, table, group.id, "table")
    }

    pub(super) fn add_global(&self, group: &Group, global: Global) -> JsResult<Handle> {
        push_capped(&mut group.handles.borrow_mut().globals, global, group.id, "global")
    }

    /// The function a handle names, with its group
    pub(super) fn func(&self, handle: Handle) -> JsResult<(Rc<Group>, Func)> {
        let group = self.group(handle.group)?;
        let func = group.handles.borrow().funcs.get(handle.index).copied();
        Ok((group, func.ok_or_else(|| unknown("WebAssembly function"))?))
    }

    pub(super) fn memory(&self, handle: Handle) -> JsResult<(Rc<Group>, Memory)> {
        let group = self.group(handle.group)?;
        let memory = group.handles.borrow().memories.get(handle.index).map(|entry| entry.memory);
        Ok((group, memory.ok_or_else(|| unknown("memory"))?))
    }

    pub(super) fn table(&self, handle: Handle) -> JsResult<(Rc<Group>, Table)> {
        let group = self.group(handle.group)?;
        let table = group.handles.borrow().tables.get(handle.index).copied();
        Ok((group, table.ok_or_else(|| unknown("table"))?))
    }

    pub(super) fn global(&self, handle: Handle) -> JsResult<(Rc<Group>, Global)> {
        let group = self.group(handle.group)?;
        let global = group.handles.borrow().globals.get(handle.index).copied();
        Ok((group, global.ok_or_else(|| unknown("global"))?))
    }

    /// Every live group (to copy memories across)
    pub(super) fn all_groups(&self) -> Vec<Rc<Group>> {
        self.groups.borrow().values().cloned().collect()
    }

    /// Keep a compiled module for as long as `js_object` (its
    /// `WebAssembly.Module`) lives. Returns its handle.
    pub(super) fn add_module(&self, module: Module, js_object: &JsObject) -> JsResult<u32> {
        if self.modules.borrow().len() >= MAX_LIVE_MODULES {
            return Err(JsNativeError::range()
                .with_message(format!("more than {MAX_LIVE_MODULES} WebAssembly modules alive at once"))
                .into());
        }
        let id = self.last_module_id.get().checked_add(1).ok_or_else(|| {
            JsError::from(JsNativeError::range().with_message("this page compiled too many WebAssembly modules"))
        })?;
        self.last_module_id.set(id);
        let live = LiveModule { module, js_object: js_object.downgrade() };
        self.modules.borrow_mut().insert(id, live);
        Ok(id)
    }

    /// The module a handle from JavaScript names
    pub(super) fn module(&self, handle: &JsValue) -> JsResult<Module> {
        let id = handle
            .as_number()
            .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX))
            .map(|n| n as u32);
        id.and_then(|id| self.modules.borrow().get(&id).map(|live| live.module.clone()))
            .ok_or_else(|| unknown("module"))
    }

    /// Drop the groups whose owner was collected and the modules whose
    /// `WebAssembly.Module` was. Returns how many groups were dropped.
    ///
    /// Must only run between tasks, with no wasm running.
    pub(crate) fn free_dead(&self) -> usize {
        if !self.callers.borrow().is_empty() {
            return 0;
        }
        self.modules.borrow_mut().retain(|_, live| live.js_object.is_alive());
        let page_group = self.page_group.get();
        let mut groups = self.groups.borrow_mut();
        let before = groups.len();
        groups.retain(|id, group| Some(*id) == page_group || group.owner_weak.is_alive());
        before - groups.len()
    }

    /// How much WebAssembly the document holds
    pub(crate) fn counts(&self) -> WasmCounts {
        let mut counts = WasmCounts {
            modules: self.modules.borrow().len(),
            groups: self.groups.borrow().len(),
            ..Default::default()
        };
        for group in self.all_groups() {
            let memories: Vec<Memory> = group.handles.borrow().memories.iter().map(|entry| entry.memory).collect();
            counts.memories += memories.len();
            let bytes = self.with_store(&group, |store| {
                memories.iter().map(|memory| memory.data(&store).len()).sum::<usize>()
            });
            counts.memory_bytes += bytes.unwrap_or(0);
        }
        counts
    }
}

/// Add `item` to one of a group's lists, unless the list is full
fn push_capped<T>(list: &mut Vec<T>, item: T, group: GroupId, what: &str) -> JsResult<Handle> {
    if list.len() >= MAX_HANDLES_PER_GROUP {
        return Err(JsNativeError::range()
            .with_message(format!("too many WebAssembly {what} handles in one instance"))
            .into());
    }
    list.push(item);
    Ok(Handle { group, index: list.len() - 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_go_to_javascript_and_back() {
        for (group, index) in [(1, 0), (7, 12_345), (MAX_GROUP_ID, MAX_HANDLES_PER_GROUP - 1)] {
            let handle = Handle { group: GroupId(group), index };
            let number = handle.to_js().as_number().unwrap();
            assert_eq!(Handle::from_number(number), Some(handle));
        }
    }

    #[test]
    fn made_up_handles_are_refused() {
        let too_big = f64::from(MAX_GROUP_ID + 1) * (1u64 << INDEX_BITS) as f64;
        for number in [-1.0, 0.5, f64::NAN, f64::INFINITY, too_big, 1e300] {
            assert_eq!(Handle::from_number(number), None, "{number}");
        }
    }

    #[test]
    fn dropped_owners_free_their_group_but_not_the_page_group() {
        let page = WasmPage::default();
        let (page_group, page_owner) = page.page_group().unwrap();
        let (_, owner) = page.new_group().unwrap();
        drop((page_group, page_owner, owner));
        boa_gc::force_collect();
        assert_eq!(page.free_dead(), 1);
        assert_eq!(page.counts().groups, 1);
        assert!(page.page_group().is_ok());
    }

    #[test]
    fn a_group_that_script_holds_stays() {
        let page = WasmPage::default();
        let (group, owner) = page.new_group().unwrap();
        boa_gc::force_collect();
        assert_eq!(page.free_dead(), 0);
        assert!(page.group(group.id).is_ok());
        drop(owner);
    }
}
