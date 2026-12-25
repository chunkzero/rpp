//! Error types for the WASM component host.

use std::path::PathBuf;

use thiserror::Error;

/// Result alias for the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors produced while compiling, instantiating, or running a component.
#[derive(Debug, Error)]
pub enum Error {
    /// The engine could not be constructed.
    #[error("failed to construct WASM engine: {0}")]
    Engine(#[source] wasmtime::Error),
    /// The epoch ticker thread could not be started.
    #[error("failed to start WASM epoch ticker: {0}")]
    EpochTicker(#[source] std::io::Error),
    /// The runtime for WASI timers and I/O could not be started.
    #[error("failed to start the WASI runtime: {0}")]
    Runtime(#[source] std::io::Error),
    /// The current directory could not be resolved for a relative cache path.
    #[error("failed to resolve the current directory for the WASM compilation cache: {0}")]
    CurrentDir(#[source] std::io::Error),
    /// The compiled component cache directory could not be created.
    #[error("failed to create WASM compilation cache {path}: {source}")]
    CacheDir {
        /// Cache directory.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Reading the component file failed.
    #[error("failed to read component file {path}: {source}")]
    Io {
        /// Component path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The component failed to compile.
    #[error("failed to compile component {path}: {source}")]
    Compile {
        /// Component path.
        path: PathBuf,
        /// Compiler error.
        #[source]
        source: wasmtime::Error,
    },
    /// The component imports a capability that was not granted.
    #[error("component requires denied capability `{0}`")]
    DeniedCapability(String),
    /// An exported function could not be found.
    #[error("component export `{0}` was not found")]
    MissingExport(String),
    /// The export has an `async` WIT type, which needs an async host.
    #[error("component export `{0}` is an async function, which rpp cannot call")]
    AsyncExport(String),
    /// A dynamic value did not match its WIT type.
    #[error("component value error: {0}")]
    Value(String),
    /// A guest call trapped.
    #[error("guest trapped: {}", trap_message(.0))]
    Trap(#[source] wasmtime::Error),
    /// The guest failed after the host denied a memory allocation.
    #[error(
        "linear memory growth beyond the {limit}-byte limit was denied during this call ({})",
        .source.root_cause()
    )]
    MemoryGrowthDenied {
        /// Maximum total linear memory in bytes.
        limit: usize,
        /// The failure observed after the denial.
        #[source]
        source: wasmtime::Error,
    },
    /// The guest failed after the host denied growing a table.
    #[error(
        "table growth beyond the fixed {limit}-element limit was denied during this call ({})",
        .source.root_cause()
    )]
    TableGrowthDenied {
        /// Maximum total table elements.
        limit: usize,
        /// The failure observed after the denial.
        #[source]
        source: wasmtime::Error,
    },
    /// Copying guest data to the host exceeded the budget derived from this memory limit in bytes.
    #[error("the call copied more data to the host than the {0}-byte memory limit allows")]
    HostcallFuel(usize),
    /// A guest call exceeded its deadline.
    #[error("execution deadline of {0:?} exceeded")]
    Timeout(std::time::Duration),
    /// Configuring a WASI preopen failed.
    #[error("failed to configure WASI directory {path}: {source}")]
    WasiDirectory {
        /// Host directory.
        path: PathBuf,
        /// WASI configuration error.
        #[source]
        source: wasmtime::Error,
    },
}

/// The cause of a trap, then Wasmtime's context, which holds the guest backtrace.
fn trap_message(error: &wasmtime::Error) -> String {
    let (cause, context) = (error.root_cause().to_string(), error.to_string());
    if cause == context {
        cause
    } else {
        format!("{cause}\n{context}")
    }
}
