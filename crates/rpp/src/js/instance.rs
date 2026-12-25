//! [`JsPluginInstance`]: a live, per-worker TypeScript plugin.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use rpp_js::{Call, Cancellation, Clock, Engine, Output, Runtime};
use serde_json::{json, Value};

use super::factory::JsPluginFactory;
use super::host::{JsHost, Phase};
use super::log;
use crate::error::{Error, Result};
use crate::model::{
    BuildStats, GeneratorHost, PackFile, PluginFactory, PluginInstance, ProcessOutcome, RuleReport,
};
use crate::util::hash::HashWriter;

thread_local! {
    // The last owner stops the watchdog before thread-local teardown.
    static ENGINE: RefCell<Weak<Engine>> = const { RefCell::new(Weak::new()) };
}

/// The current thread's engine, created on first use.
pub(super) fn engine() -> std::result::Result<Rc<Engine>, String> {
    ENGINE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(engine) = slot.upgrade() {
            return Ok(engine);
        }
        let engine = Rc::new(Engine::new().map_err(|e| e.to_string())?);
        *slot = Rc::downgrade(&engine);
        Ok(engine)
    })
}

/// A fixed clock at the epoch whose random seed hashes `parts`.
fn fixed_clock(parts: &[&str]) -> Clock {
    let mut writer = HashWriter::new();
    for part in parts {
        writer.write_str(part);
    }
    Clock::Fixed {
        timestamp_ms: 0,
        seed: writer.finish(),
    }
}

/// The clock for evaluating the bundle and running `init`, identical in validation
/// and in every instance so module-level code is deterministic.
pub(super) fn module_clock(id: &str) -> Clock {
    fixed_clock(&[id])
}

/// Why a runtime operation failed.
enum Failure {
    Load(String),
    Call(String),
}

fn render(error: &rpp_js::Error) -> String {
    error.to_string().trim_end().to_string()
}

pub(super) struct JsPluginInstance {
    /// The runtime for processors and lint rules; module state persists between files.
    file_runtime: Option<Runtime>,
    factory: JsPluginFactory,
    cancellation: Cancellation,
    // Runtimes must drop before their engine.
    engine: Rc<Engine>,
}

impl JsPluginInstance {
    pub(super) fn new(factory: JsPluginFactory) -> Result<Self> {
        let id = factory.shared().id.clone();
        let engine = engine().map_err(|message| Error::PluginLoad {
            plugin: id.clone(),
            message,
        })?;
        let mut instance = Self {
            file_runtime: None,
            factory,
            cancellation: Cancellation::new(),
            engine,
        };
        if instance.factory.processors().is_empty() {
            return Ok(instance);
        }
        match instance.load_runtime() {
            Ok(runtime) => instance.file_runtime = Some(runtime),
            Err(Failure::Load(message) | Failure::Call(message)) => {
                return Err(Error::PluginLoad {
                    plugin: id,
                    message,
                })
            }
        }
        Ok(instance)
    }

    fn id(&self) -> &str {
        &self.factory.shared().id
    }

    /// The clock for a call: real when the plugin may read both clocks and randomness,
    /// otherwise fixed and seeded by `parts`.
    fn clock(&self, parts: &[&str]) -> Clock {
        let permissions = &self.factory.shared().access.permissions;
        if permissions.clocks && permissions.random {
            Clock::Real
        } else {
            fixed_clock(parts)
        }
    }

    /// Evaluate the bundle in a new runtime and call `init`.
    fn load_runtime(&self) -> std::result::Result<Runtime, Failure> {
        let shared = self.factory.shared();
        let clock = module_clock(&shared.id);
        let (mut runtime, logs) = self
            .engine
            .load(
                &shared.id,
                &shared.bundle,
                shared.limits,
                clock,
                &self.cancellation,
            )
            .map_err(|e| Failure::Load(render(&e)))?;
        log::emit(&shared.id, &logs);
        let mut host = shared.host(Phase::Load, None);
        self.call(
            &mut runtime,
            "init",
            shared.init.clone(),
            None,
            clock,
            &mut host,
        )
        .map_err(|failure| match failure {
            Failure::Call(message) => Failure::Load(message),
            load => load,
        })?;
        Ok(runtime)
    }

    fn call(
        &self,
        runtime: &mut Runtime,
        export: &str,
        args: Value,
        bytes: Option<Vec<u8>>,
        clock: Clock,
        host: &mut JsHost<'_>,
    ) -> std::result::Result<Output, Failure> {
        let call = Call {
            export,
            args,
            bytes,
            clock,
        };
        let output = runtime
            .call(&self.engine, call, host, &self.cancellation)
            .map_err(|e| {
                #[cfg(feature = "wasm")]
                if matches!(e, rpp_js::Error::Deadline) {
                    if let Some(message) = host.components.timeout.take() {
                        return Failure::Call(message);
                    }
                }
                Failure::Call(render(&e))
            })?;
        log::emit(self.id(), &output.logs);
        Ok(output)
    }

    /// Run `export` in a fresh runtime.
    fn run_fresh<'a>(
        &'a self,
        phase: Phase,
        export: &str,
        args: Value,
        generator: Option<&'a mut dyn GeneratorHost>,
    ) -> std::result::Result<(), Failure> {
        let clock = self.clock(&[self.id()]);
        let mut runtime = self.load_runtime()?;
        let mut host = self.factory.shared().host(phase, generator);
        self.call(&mut runtime, export, args, None, clock, &mut host)
            .map(drop)
    }

    /// The runtime kept from the last file, or a new one.
    fn take_file_runtime(&mut self) -> Result<Runtime> {
        match self.file_runtime.take() {
            Some(runtime) => Ok(runtime),
            None => self.load_runtime().map_err(|failure| match failure {
                Failure::Load(message) | Failure::Call(message) => self.load_error(message),
            }),
        }
    }

    fn load_error(&self, message: String) -> Error {
        Error::PluginLoad {
            plugin: self.id().to_string(),
            message,
        }
    }
}

impl PluginInstance for JsPluginInstance {
    fn process(&mut self, processor: &str, file: &mut PackFile) -> Result<ProcessOutcome> {
        let (plugin, path) = (self.id().to_string(), file.path.clone());
        let processor_error = |message: String| Error::Processor {
            plugin: plugin.clone(),
            processor: processor.to_string(),
            file: path.clone(),
            message,
        };
        let clock = self.clock(&[self.id(), processor, &file.path]);
        let mut runtime = self.take_file_runtime()?;

        let original = std::mem::take(&mut file.contents);
        let mut host = self.factory.shared().host(Phase::Processor, None);
        let result = self.call(
            &mut runtime,
            "process",
            json!({ "processor": processor, "path": path }),
            Some(original.clone()),
            clock,
            &mut host,
        );
        if !runtime.is_terminated() {
            self.file_runtime = Some(runtime);
        }
        let output = match result {
            Ok(output) => output,
            Err(Failure::Load(message) | Failure::Call(message)) => {
                file.contents = original;
                return Err(processor_error(message));
            }
        };
        let (Some(contents), Some((new_path, dropped))) = (output.bytes, host.file.take()) else {
            file.contents = original;
            return Err(processor_error("processor did not return the file".into()));
        };

        let modified = new_path != path || contents != original;
        file.path = new_path;
        file.contents = contents;
        Ok(if dropped {
            ProcessOutcome::Dropped
        } else if modified {
            ProcessOutcome::Modified
        } else {
            ProcessOutcome::Unchanged
        })
    }

    fn check(&mut self, rule: &str, file: &PackFile) -> Result<RuleReport> {
        let clock = self.clock(&[self.id(), rule, &file.path]);
        let mut runtime = self.take_file_runtime()?;
        let mut host = self.factory.shared().host(Phase::Rule, None);
        let result = self.call(
            &mut runtime,
            "check",
            json!({ "rule": rule, "path": file.path }),
            Some(file.contents.clone()),
            clock,
            &mut host,
        );
        let messages = std::mem::take(&mut host.reports);
        if !runtime.is_terminated() {
            self.file_runtime = Some(runtime);
        }
        let failure = result.err().map(|failure| match failure {
            Failure::Load(message) | Failure::Call(message) => message,
        });
        Ok(RuleReport { messages, failure })
    }

    fn generate(&mut self, host: &mut dyn GeneratorHost) -> Result<()> {
        if !self.factory.shared().handlers.generator {
            return Ok(());
        }
        self.run_fresh(Phase::Generator, "generate", Value::Null, Some(host))
            .map_err(|failure| match failure {
                Failure::Load(message) => self.load_error(message),
                Failure::Call(message) => Error::Generator {
                    plugin: self.id().to_string(),
                    message,
                },
            })
    }

    fn on_build_start(&mut self) -> Result<()> {
        if !self.factory.shared().handlers.on_start {
            return Ok(());
        }
        self.hook("on_start", "onStart", Value::Null)
    }

    fn on_build_finish(&mut self, stats: &BuildStats) -> Result<()> {
        if !self.factory.shared().handlers.on_finish {
            return Ok(());
        }
        let args = json!({
            "processed": stats.processed,
            "cached": stats.cached,
            "generated": stats.generated,
            "dropped": stats.dropped,
        });
        self.hook("on_finish", "onFinish", args)
    }
}

impl JsPluginInstance {
    fn hook(&self, hook: &str, export: &str, args: Value) -> Result<()> {
        self.run_fresh(Phase::Hook, export, args, None)
            .map_err(|failure| match failure {
                Failure::Load(message) => self.load_error(message),
                Failure::Call(message) => Error::Hook {
                    plugin: self.id().to_string(),
                    hook: hook.to_string(),
                    message,
                },
            })
    }
}
