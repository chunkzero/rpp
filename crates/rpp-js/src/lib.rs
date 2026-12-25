//! TypeScript bundling (Rolldown) and sandboxed execution (V8 through `deno_core`)
//! for rpp plugins.
//!
//! [`bundle`] turns an entry module into one ESM file with a source map. An
//! [`Engine`] owns the per-thread executor and watchdog; each [`Runtime`] is one
//! isolate holding one evaluated bundle, and [`Runtime::call`] invokes its exports.
//! Runtimes are `!Send`: create, call and drop them on their engine's thread.

#![deny(missing_docs)]

mod allocator;
mod bundle;
mod deadline;
mod engine;
mod error;
mod extensions;
mod host;
mod isolate;
mod model;
mod pack;
mod profile;
mod runtime;
mod sourcemap;
mod termination;

pub use bundle::{bundle, Bundle, BundlePackage, BundleRequest};
pub use engine::{Engine, Runtime};
pub use error::{Error, Result};
pub use model::{Call, Cancellation, Clock, Host, HostReply, Limits, Log, LogLevel, Output};
pub use pack::{pack, PackOutput, PackRequest};

/// Ambient TypeScript declarations for the globals the runtime provides.
pub const GLOBALS_DTS: &str = include_str!("globals.d.ts");

/// The bundler and runtime versions this build pins. Bundles and plugin results may differ
/// between versions, so caches of them should key on this.
pub const ENGINE_VERSION: &str =
    "rolldown@1.6.0 oxc@0.164.0 deno_core@0.415.0 deno_web@0.293.0 deno_webidl@0.262.0";

#[cfg(test)]
mod tests {
    use super::ENGINE_VERSION;

    #[test]
    fn engine_version_matches_dependency_pins() {
        let manifest = include_str!("../Cargo.toml");
        let dependencies = manifest
            .split("[dependencies]")
            .nth(1)
            .and_then(|rest| rest.split("\n[").next())
            .expect("[dependencies] table");
        for pin in ENGINE_VERSION.split(' ') {
            let (name, version) = pin.split_once('@').expect("name@version");
            assert!(
                dependencies
                    .lines()
                    .any(|line| line.starts_with(&format!("{name} "))
                        && line.contains(&format!("\"={version}\""))),
                "{name} is not pinned to ={version} in Cargo.toml"
            );
        }
    }
}
