//! Runs guest calls to completion within a deadline, from any thread.

use std::future::Future;
use std::pin::pin;
use std::sync::OnceLock;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::runtime::Runtime;

use crate::{Error, Result};

/// The runtime for WASI timers and I/O, created once and never dropped: Tokio panics when one is
/// dropped inside another.
fn runtime() -> Result<&'static Runtime> {
    static RUNTIME: OnceLock<std::io::Result<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("rpp-wasm-wasi")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| Error::Runtime(std::io::Error::new(error.kind(), error.to_string())))
}

/// Run `call`, dropping it with [`Error::Timeout`] at `deadline` if it is waiting in the host.
/// Epoch interruption must stop it while guest code runs.
///
/// The caller may already be inside another Tokio runtime, whose scheduler makes no progress
/// while its thread is blocked here. A call that has to wait therefore moves to its own thread.
pub(crate) fn run<T: Send>(
    deadline: Duration,
    call: impl Future<Output = wasmtime::Result<T>> + Send,
) -> Result<wasmtime::Result<T>> {
    let runtime = runtime()?;
    let guard = runtime.enter();
    // The caller's runtime may also have a task budget, which nothing would renew here.
    let mut call = pin!(tokio::task::unconstrained(tokio::time::timeout(
        deadline, call
    )));
    let first = call.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    drop(guard);
    let output = match first {
        Poll::Ready(output) => output,
        // `block_on` polls again right away, which replaces the waker of the first poll.
        Poll::Pending => std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("rpp-wasm-wait".into())
                .spawn_scoped(scope, || runtime.block_on(call))
                .map_err(Error::Runtime)?
                .join()
                .map_err(|panic| std::panic::resume_unwind(panic))
        })?,
    };
    output.map_err(|_| Error::Timeout(deadline))
}
