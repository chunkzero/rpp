//! Runs guest calls to completion on the calling thread, within a deadline.

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::Duration;

use tokio::runtime::Runtime;

use crate::{Error, Result};

/// Drives WASI timers and I/O on its own thread. Callers may already be inside another Tokio
/// runtime, which cannot be blocked on again and makes no progress while its thread waits here.
fn runtime() -> Result<&'static Runtime> {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("rpp-wasm-wasi")
        .enable_all()
        .build()
        .map_err(Error::Runtime)?;
    Ok(RUNTIME.get_or_init(|| runtime))
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Block on `call`, dropping it with [`Error::Timeout`] at `deadline` if it is waiting in the
/// host. Epoch interruption must stop it while guest code runs.
pub(crate) fn run<T>(
    deadline: Duration,
    call: impl Future<Output = wasmtime::Result<T>>,
) -> Result<wasmtime::Result<T>> {
    let _guard = runtime()?.enter();
    // The caller's own runtime may have a task budget, which nothing would renew here.
    let mut call = pin!(tokio::task::unconstrained(tokio::time::timeout(
        deadline, call
    )));
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        match call.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output.map_err(|_| Error::Timeout(deadline)),
            Poll::Pending => std::thread::park(),
        }
    }
}
