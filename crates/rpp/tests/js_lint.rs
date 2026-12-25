//! Lint rules declared by TypeScript plugins.

#![cfg(feature = "js")]

mod common;

use std::sync::Arc;

use common::js::{plugin, try_load_in, write_file};
use common::Project;
use rpp::config::LintLevel;
use rpp::engine::{Engine, LintFinding};
use rpp::js::JsPluginFactory;

const MANIFEST: &str = r#"{ "name": "ts-test", "version": "1.0.0", "entry": "src/plugin.ts" }"#;

const ELEMENTS: &str = r##"
import { definePlugin } from "rpp";
let runs = 0;
export default definePlugin<{ max: number }>({
  generate(ctx) {
    ctx.emit("assets/shop/models/generated.json", '{"elements":[1,2,3]}');
    ctx.emitOverlay({ min: 34 }, "assets/shop/models/overlay.json", '{"elements":[1,2]}');
  },
  rules: {
    elements: {
      files: "assets/*/models/**/*.json",
      check(ctx, file) {
        runs += 1;
        const count = JSON.parse(file.text).elements?.length ?? 0;
        if (count > ctx.options.max) ctx.report(`${count} elements in run ${runs}`);
      },
    },
    optional: {
      files: ["**/*.txt"],
      level: "off",
      check(ctx, file) {
        ctx.report(`${ctx.plugin} saw ${file.bytes.length} bytes`);
      },
    },
  },
});
"##;

fn load(project: &Project, source: &str, options: &str) -> rpp::Result<JsPluginFactory> {
    let dir = project.root().join("plugin");
    write_file(&dir, "rpp.json", MANIFEST);
    write_file(&dir, "src/plugin.ts", source);
    try_load_in(project.root(), &dir, &plugin(options))
}

/// An engine with one worker, so module state shows how often a rule ran.
fn engine(
    project: &Project,
    source: &str,
    options: &str,
    levels: &[(&str, LintLevel)],
) -> rpp::Result<Engine> {
    let mut config = project.config();
    config.build.workers = 1;
    config.lint.rules = levels
        .iter()
        .map(|(rule, level)| (rule.to_string(), *level))
        .collect();
    Engine::builder(config)
        .project_root(project.root())
        .plugin(Arc::new(load(project, source, options)?))
        .build_engine()
}

fn messages(findings: &[LintFinding]) -> Vec<&str> {
    findings.iter().map(|f| f.message.as_str()).collect()
}

#[test]
fn checks_the_finished_pack_and_reruns_only_changed_files() {
    let project = Project::new();
    project.write_src("assets/shop/models/a.json", r#"{"elements":[1,2]}"#);
    project.write_src("assets/shop/models/small.json", r#"{"elements":[1]}"#);
    let build = engine(&project, ELEMENTS, r#"{"max":1}"#, &[]).unwrap();
    let first = build.build().unwrap().lint;
    assert_eq!(
        messages(&first),
        [
            "`assets/shop/models/a.json`: 2 elements in run 1",
            "`assets/shop/models/generated.json`: 3 elements in run 2",
            "`ts-test_34-max/assets/shop/models/overlay.json`: 2 elements in run 4",
        ]
    );
    assert_eq!(first[0].rule, "ts-test/elements");
    assert_eq!(first[0].level, LintLevel::Warn);
    assert_eq!(first[0].path, "assets/shop/models/a.json");

    assert_eq!(build.build().unwrap().lint, first, "cached results");
    project.write_src("assets/shop/models/a.json", r#"{"elements":[1,2,3,4]}"#);
    let edited = build.build().unwrap().lint;
    assert_eq!(
        edited[0].message,
        "`assets/shop/models/a.json`: 4 elements in run 5"
    );
    assert_eq!(edited[1..], first[1..]);

    let relaxed = engine(&project, ELEMENTS, r#"{"max":3}"#, &[]).unwrap();
    assert_eq!(relaxed.build().unwrap().lint.len(), 1, "options changed");
}

#[test]
fn project_levels_apply_to_plugin_rules() {
    let project = Project::new();
    project.write_src("notes.txt", "hello");
    let levels = [
        ("ts-test/elements", LintLevel::Off),
        ("ts-test/optional", LintLevel::Error),
    ];
    let findings = engine(&project, ELEMENTS, r#"{"max":0}"#, &levels)
        .unwrap()
        .lint()
        .unwrap();
    assert_eq!(messages(&findings), ["`notes.txt`: ts-test saw 5 bytes"]);
    assert_eq!(findings[0].level, LintLevel::Error);

    for (rule, expected) in [
        ("other/elements", "the project has no plugin `other`"),
        (
            "ts-test/element",
            "its rules are `ts-test/elements`, `ts-test/optional`",
        ),
    ] {
        let levels = [(rule, LintLevel::Warn)];
        let error = engine(&project, ELEMENTS, r#"{"max":0}"#, &levels)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn a_throwing_rule_reports_the_file_and_checks_the_others() {
    let project = Project::new();
    project.write_src("a.txt", "bad");
    project.write_src("b.txt", "good");
    let source = r##"
import { definePlugin } from "rpp";
export default definePlugin({
  rules: {
    strict: {
      files: "*.txt",
      async check(ctx, file) {
        ctx.report("seen");
        if (file.text === "bad") throw new Error("cannot read this");
      },
    },
  },
});
"##;
    let engine = engine(&project, source, "{}", &[]).unwrap();
    for _ in 0..2 {
        let findings = engine.build().unwrap().lint;
        let messages = messages(&findings);
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert_eq!(messages[0], "`a.txt`: seen");
        assert!(
            messages[1].starts_with("`a.txt`: the rule failed: Error: cannot read this"),
            "{messages:?}"
        );
        assert_eq!(messages[2], "`b.txt`: seen");
    }
}

#[test]
fn rejects_invalid_rule_declarations() {
    let project = Project::new();
    for (rules, expected) in [
        (
            "{ a: { check() {} } }",
            "rule `a` needs a non-empty `files`",
        ),
        (r#"{ a: { files: "*" } }"#, "rule `a` needs a `check`"),
        (
            r#"{ a: { files: "*", level: "warning", check() {} } }"#,
            "rule `a` level must be",
        ),
        (
            r#"{ "a/b": { files: "*", check() {} } }"#,
            "rule name `a/b` must match",
        ),
        (
            r#"{ a: { files: "a**", check() {} } }"#,
            "rule `a`: invalid glob",
        ),
    ] {
        let source = format!("export default {{ rules: {rules} }};");
        let error = load(&project, &source, "{}").err().unwrap().to_string();
        assert!(error.contains(expected), "{error}");
    }
}
