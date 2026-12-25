//! Live dynamic component instances.

use std::time::Duration;

use wasmtime::component::{ComponentExportIndex, Instance, Val};
use wasmtime::{Store, Trap};

use crate::engine::ticks_for;
use crate::executor;
use crate::store::{Growth, StoreData, MAX_TABLE_ELEMENTS};
use crate::value::{from_wasmtime, to_wasmtime};
use crate::{Error, Limits, Result, Value};

/// A live component instance.
pub struct WasmInstance {
    pub(crate) store: Store<StoreData>,
    pub(crate) instance: Instance,
    pub(crate) epoch_ticks: u64,
    pub(crate) limits: Limits,
}

impl WasmInstance {
    /// Call a flattened export path discovered in [`crate::Schema`].
    pub fn call(&mut self, path: &str, params: &[Value]) -> Result<Vec<Value>> {
        self.call_with_ticks(path, params, self.epoch_ticks, self.limits.deadline)
    }

    /// Like [`Self::call`], with the deadline capped at `limit`. A timeout reports
    /// the effective deadline.
    pub fn call_with_deadline(
        &mut self,
        path: &str,
        params: &[Value],
        limit: Duration,
    ) -> Result<Vec<Value>> {
        let deadline = limit.min(self.limits.deadline);
        self.call_with_ticks(path, params, ticks_for(deadline), deadline)
    }

    fn call_with_ticks(
        &mut self,
        path: &str,
        params: &[Value],
        ticks: u64,
        deadline: Duration,
    ) -> Result<Vec<Value>> {
        let mut parent: Option<ComponentExportIndex> = None;
        let mut segments = path.split('#').peekable();
        let function_name = loop {
            let segment = segments
                .next()
                .ok_or_else(|| Error::MissingExport(path.to_string()))?;
            if segments.peek().is_none() {
                break segment;
            }
            parent = Some(
                self.instance
                    .get_export_index(&mut self.store, parent.as_ref(), segment)
                    .ok_or_else(|| Error::MissingExport(path.to_string()))?,
            );
        };
        let function_index = self
            .instance
            .get_export_index(&mut self.store, parent.as_ref(), function_name)
            .ok_or_else(|| Error::MissingExport(path.to_string()))?;
        let function = self
            .instance
            .get_func(&mut self.store, function_index)
            .ok_or_else(|| Error::MissingExport(path.to_string()))?;

        let params = params.iter().map(to_wasmtime).collect::<Vec<_>>();
        let ty = function.ty(&self.store);
        if ty.async_() {
            return Err(Error::AsyncExport(path.to_string()));
        }
        let result_count = ty.results().len();
        let mut results = vec![Val::Bool(false); result_count];
        self.store.data_mut().growth_denied = None;
        self.store.set_epoch_deadline(ticks);
        executor::run(
            deadline,
            function.call_async(&mut self.store, &params, &mut results),
        )?
        .map_err(|error| map_trap(error, &self.store, self.limits.memory_bytes, deadline))?;
        results.into_iter().map(from_wasmtime).collect()
    }
}

pub(crate) fn map_trap(
    error: wasmtime::Error,
    store: &Store<StoreData>,
    memory_bytes: usize,
    deadline: Duration,
) -> Error {
    match error.downcast_ref::<Trap>() {
        Some(Trap::Interrupt) => Error::Timeout(deadline),
        Some(Trap::HostcallFuelExhausted) => Error::HostcallFuel(memory_bytes),
        _ => match store.data().growth_denied {
            Some(Growth::Memory) => Error::MemoryGrowthDenied {
                limit: memory_bytes,
                source: error,
            },
            Some(Growth::Table) => Error::TableGrowthDenied {
                limit: MAX_TABLE_ELEMENTS,
                source: error,
            },
            None => Error::Trap(error),
        },
    }
}
