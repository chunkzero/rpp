//! Integration tests for dynamic component libraries.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use rpp_wasm::{Error, Limits, Permissions, Value, WasmEngine};

fn target_installed() -> bool {
    let Ok(output) = Command::new("rustc").args(["--print", "sysroot"]).output() else {
        return false;
    };
    Path::new(String::from_utf8_lossy(&output.stdout).trim())
        .join("lib/rustlib/wasm32-wasip2/lib")
        .is_dir()
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

struct BuiltFixture {
    _target: tempfile::TempDir,
    wasm: PathBuf,
}

fn build_fixture(crate_dir: &Path, stem: &str) -> Option<&'static BuiltFixture> {
    static MATH: OnceLock<Option<BuiltFixture>> = OnceLock::new();
    MATH.get_or_init(|| compile_fixture(crate_dir, stem))
        .as_ref()
}

fn compile_fixture(crate_dir: &Path, stem: &str) -> Option<BuiltFixture> {
    if !target_installed() {
        eprintln!("SKIP: wasm32-wasip2 unavailable");
        return None;
    }
    let target = tempfile::tempdir().expect("temporary fixture target");
    let status = Command::new("cargo")
        .current_dir(crate_dir)
        .env("CARGO_TARGET_DIR", target.path())
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "wasm32-wasip2",
        ])
        .status()
        .expect("spawn cargo");
    assert!(status.success(), "guest build failed in {crate_dir:?}");
    Some(BuiltFixture {
        wasm: target
            .path()
            .join("wasm32-wasip2")
            .join("release")
            .join(format!("{stem}.wasm")),
        _target: target,
    })
}

#[test]
fn schema_and_dynamic_call() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(Limits::default(), None).unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    assert!(component.schema().functions.iter().any(|f| f.path == "add"));

    let mut instance = component.instantiate(Permissions::default()).unwrap();
    let results = instance
        .call("add", &[Value::S32(2), Value::S32(40)])
        .unwrap();
    assert_eq!(results, vec![Value::S32(42)]);
}

#[test]
fn timeout_interrupts_guest() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(
        Limits {
            deadline: Duration::from_millis(100),
            ..Limits::default()
        },
        None,
    )
    .unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    match instance.call("spin", &[]) {
        Err(Error::Timeout(_)) => {}
        other => panic!("expected timeout, got {other:?}"),
    }
}

#[test]
fn call_with_deadline_caps_timeout() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(Limits::default(), None).unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    let limit = Duration::from_millis(100);
    match instance.call_with_deadline("spin", &[], limit) {
        Err(Error::Timeout(reported)) => assert_eq!(reported, limit),
        other => panic!("expected timeout, got {other:?}"),
    }
}

#[test]
fn sleeping_returns_immediately_on_fixed_clock() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(Limits::default(), None).unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    let started = std::time::Instant::now();
    let results = instance.call("sleep-hour", &[]).unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(results, vec![Value::U64(0)]);
}

#[test]
fn deadline_covers_waits_in_the_host() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(Limits::default(), None).unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    let permissions = Permissions {
        clocks: true,
        ..Permissions::default()
    };
    let mut instance = component.instantiate(permissions).unwrap();
    let started = std::time::Instant::now();
    let limit = Duration::from_millis(100);
    match instance.call_with_deadline("sleep-hour", &[], limit) {
        Err(Error::Timeout(reported)) => assert_eq!(reported, limit),
        other => panic!("expected timeout, got {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn lifts_byte_list_beyond_default_hostcall_fuel() {
    let Some(fixture) = build_fixture(&fixture("math-component"), "math_component") else {
        return;
    };
    let engine = WasmEngine::new(Limits::default(), None).unwrap();
    let component = engine.load(&fixture.wasm).unwrap();
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    // Wasmtime's default hostcall fuel lifts at most about 4 MiB of `list<u8>`.
    let len = 5 << 20;
    let results = instance.call("bytes", &[Value::U32(len)]).unwrap();
    let [Value::List(bytes)] = results.as_slice() else {
        panic!("expected one list, got {results:?}");
    };
    assert_eq!(bytes.len(), len as usize);
}

fn small_component(wat: &str) -> rpp_wasm::CompiledComponent {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guest.wat");
    std::fs::write(&path, wat).unwrap();
    let limits = Limits {
        memory_bytes: 65536,
        ..Limits::default()
    };
    WasmEngine::new(limits, None).unwrap().load(&path).unwrap()
}

#[test]
fn memory_denial_is_local_to_the_failing_call() {
    let component = small_component(
        r#"(component
            (core module $m
                (memory 1)
                (func (export "grow") (result i32) i32.const 1 memory.grow)
                (func (export "abort") unreachable)
                (func (export "allocate") i32.const 1 memory.grow drop unreachable))
            (core instance $i (instantiate $m))
            (func (export "grow") (result s32) (canon lift (core func $i "grow")))
            (func (export "abort") (canon lift (core func $i "abort")))
            (func (export "allocate") (canon lift (core func $i "allocate"))))"#,
    );
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    assert_eq!(instance.call("grow", &[]).unwrap(), [Value::S32(-1)]);
    assert!(matches!(instance.call("abort", &[]), Err(Error::Trap(_))));

    let mut instance = component.instantiate(Permissions::default()).unwrap();
    assert!(matches!(
        instance.call("allocate", &[]),
        Err(Error::MemoryGrowthDenied { limit: 65536, .. })
    ));
}

#[test]
fn guest_memory_maximum_is_not_a_host_limit() {
    let component = small_component(
        r#"(component
            (core module $m
                (memory 1 1)
                (func (export "allocate") i32.const 1 memory.grow drop unreachable))
            (core instance $i (instantiate $m))
            (func (export "allocate") (canon lift (core func $i "allocate"))))"#,
    );
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    assert!(matches!(
        instance.call("allocate", &[]),
        Err(Error::Trap(_))
    ));
}

#[test]
fn oversized_initial_memory_reports_the_cap() {
    let component =
        small_component("(component (core module $m (memory 2)) (core instance (instantiate $m)))");
    assert!(matches!(
        component.instantiate(Permissions::default()),
        Err(Error::MemoryGrowthDenied { limit: 65536, .. })
    ));
}

/// Tokio defers a zero-length wait to the scheduler of the runtime it is polled in.
#[test]
fn zero_wait_inside_another_runtime_returns_at_once() {
    let component = small_component(
        r#"(component
            (import "wasi:io/poll@0.2.0" (instance $poll
                (export "pollable" (type $p (sub resource)))
                (export "[method]pollable.block" (func (param "self" (borrow $p))))))
            (alias export $poll "pollable" (type $pollable))
            (import "wasi:clocks/monotonic-clock@0.2.0" (instance $clock
                (alias outer 1 $pollable (type $outer))
                (export "pollable" (type $p (eq $outer)))
                (export "subscribe-duration" (func (param "when" u64) (result (own $p))))))
            (core func $subscribe (canon lower (func $clock "subscribe-duration")))
            (core func $block (canon lower (func $poll "[method]pollable.block")))
            (core module $m
                (import "" "subscribe" (func $subscribe (param i64) (result i32)))
                (import "" "block" (func $block (param i32)))
                (func (export "wait") i64.const 0 call $subscribe call $block))
            (core instance $i (instantiate $m (with "" (instance
                (export "subscribe" (func $subscribe))
                (export "block" (func $block))))))
            (func (export "wait") (canon lift (core func $i "wait"))))"#,
    );
    let permissions = Permissions {
        clocks: true,
        ..Permissions::default()
    };
    let mut instance = component.instantiate(permissions).unwrap();
    let outer = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let started = std::time::Instant::now();
    outer
        .block_on(async { instance.call_with_deadline("wait", &[], Duration::from_secs(10)) })
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn memory_cap_covers_all_memories() {
    let component = small_component(
        "(component (core module $m (memory 1)) \
         (core instance (instantiate $m)) (core instance (instantiate $m)))",
    );
    assert!(matches!(
        component.instantiate(Permissions::default()),
        Err(Error::MemoryGrowthDenied { limit: 65536, .. })
    ));
}

#[test]
fn table_cap_covers_all_tables() {
    let component = small_component(
        "(component (core module $m (table 600000 funcref)) \
         (core instance (instantiate $m)) (core instance (instantiate $m)))",
    );
    assert!(matches!(
        component.instantiate(Permissions::default()),
        Err(Error::TableGrowthDenied { .. })
    ));
}

#[test]
fn table_denial_reports_the_cap() {
    let component = small_component(
        r#"(component
            (core module $m
                (table 1000000 funcref)
                (func $grow (result i32) ref.null func i32.const 1 table.grow)
                (func (export "grow") (result i32) call $grow)
                (func (export "allocate") call $grow drop unreachable))
            (core instance $i (instantiate $m))
            (func (export "grow") (result s32) (canon lift (core func $i "grow")))
            (func (export "allocate") (canon lift (core func $i "allocate"))))"#,
    );
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    assert_eq!(instance.call("grow", &[]).unwrap(), [Value::S32(-1)]);
    assert!(matches!(
        instance.call("allocate", &[]),
        Err(Error::TableGrowthDenied {
            limit: 1_000_000,
            ..
        })
    ));

    let component = small_component(
        "(component (core module $m (table 1000001 funcref)) (core instance (instantiate $m)))",
    );
    assert!(matches!(
        component.instantiate(Permissions::default()),
        Err(Error::TableGrowthDenied { .. })
    ));
}

#[test]
fn traps_name_their_cause() {
    let component = small_component(
        r#"(component
            (core module $m (func $f (export "recurse") call $f))
            (core instance $i (instantiate $m))
            (func (export "recurse") (canon lift (core func $i "recurse"))))"#,
    );
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    let error = instance.call("recurse", &[]).unwrap_err().to_string();
    assert!(error.contains("call stack exhausted"), "{error}");
}

#[test]
fn aliased_results_exhaust_hostcall_fuel() {
    // Two byte lists each point at the same entire page of guest memory.
    let component = small_component(
        r#"(component
            (core module $m
                (memory (export "memory") 1)
                (data (i32.const 0) "\08\00\00\00\02\00\00\00"
                                    "\00\00\00\00\00\00\01\00"
                                    "\00\00\00\00\00\00\01\00")
                (func (export "bytes") (result i32) i32.const 0))
            (core instance $i (instantiate $m))
            (func (export "bytes") (result (list (list u8)))
                (canon lift (core func $i "bytes") (memory (core memory $i "memory")))))"#,
    );
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    let error = instance.call("bytes", &[]).unwrap_err();
    assert!(matches!(error, Error::HostcallFuel(65536)), "{error}");
}

#[test]
fn async_exports_are_rejected_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guest.wat");
    std::fs::write(
        &path,
        r#"(component
            (core module $m (func (export "run")))
            (core instance $i (instantiate $m))
            (type $run (func async))
            (func (export "run") (type $run) (canon lift (core func $i "run"))))"#,
    )
    .unwrap();
    let component = WasmEngine::new(Limits::default(), None)
        .unwrap()
        .load(&path)
        .unwrap();
    let mut instance = component.instantiate(Permissions::default()).unwrap();
    assert!(matches!(
        instance.call("run", &[]),
        Err(rpp_wasm::Error::AsyncExport(path)) if path == "run"
    ));
}
