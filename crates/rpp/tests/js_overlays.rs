//! TypeScript generators emitting pack overlays through a full engine build.

#![cfg(feature = "js")]

mod common;

use std::sync::Arc;

use common::js::{plugin, write_file};
use common::Project;
use rpp::config::{Config, FormatRange, OverlayConfig, PluginConfig};
use rpp::engine::{BuildResult, Engine};
use rpp::js::{JsPluginFactory, JsPluginSpec};
use rpp::model::PluginFactory;
use serde_json::{json, Value};

/// Emits `options.bands` as overlays and records the `pack.mcmeta` it reads.
const SHADERS: &str = r##"
import { definePlugin } from "rpp";
export default definePlugin<{ bands: [number, number?][] }>({
  generate(ctx) {
    for (const [min, max] of ctx.options.bands) {
      ctx.emitOverlay({ min, max }, "assets/minecraft/shaders/core/x.vsh", `${min}-${max ?? "max"}`);
    }
    ctx.emit("seen.mcmeta", ctx.readText("pack.mcmeta") ?? "");
  },
});
"##;

const EXTRA: &str = r##"
import { definePlugin } from "rpp";
export default definePlugin({
  generate(ctx) {
    ctx.emitOverlay({ min: 50, max: 69 }, "assets/extra/a.txt", "a");
  },
});
"##;

fn config() -> Config {
    let mut config = Config::new("test-pack", 34);
    config.pack.format.max = 69;
    config.pack.overlays = vec![OverlayConfig {
        directory: "modern".into(),
        format: FormatRange { min: 65, max: 69 },
    }];
    config
}

fn load(
    project: &Project,
    config: &Config,
    name: &str,
    source: &str,
    options: &str,
) -> Arc<dyn PluginFactory> {
    let dir = project.root().join("plugins").join(name);
    write_file(
        &dir,
        "rpp.json",
        &format!(r#"{{ "name": "{name}", "version": "1.0.0" }}"#),
    );
    write_file(&dir, "src/plugin.ts", source);
    let entry = PluginConfig {
        package: name.into(),
        ..plugin(options)
    };
    Arc::new(
        JsPluginFactory::load(JsPluginSpec {
            dir: &dir,
            project_root: project.root(),
            config,
            plugin: &entry,
            #[cfg(feature = "wasm")]
            components: Default::default(),
        })
        .unwrap(),
    )
}

fn try_build(project: &Project, config: &Config, bands: &str) -> rpp::Result<BuildResult> {
    let options = format!(r#"{{ "bands": {bands} }}"#);
    let plugins = vec![
        load(project, config, "shaders", SHADERS, &options),
        load(project, config, "extra", EXTRA, "{}"),
    ];
    Engine::builder(config.clone())
        .project_root(project.root())
        .plugins(plugins)
        .build_engine()?
        .build()
}

fn build(project: &Project, bands: &str) -> BuildResult {
    try_build(project, &config(), bands).unwrap()
}

fn overlays(project: &Project) -> Value {
    let mcmeta: Value = serde_json::from_str(&project.read_out("pack.mcmeta").unwrap()).unwrap();
    mcmeta["overlays"]["entries"].clone()
}

fn entry(directory: &str, min: u32, max: u32) -> Value {
    json!({ "directory": directory, "formats": [min, max], "min_format": min, "max_format": max })
}

#[test]
fn overlays_are_emitted_clipped_and_listed_before_configured_ones() {
    let project = Project::new();
    build(&project, "[[1, 40], [41, 60], [70, 80], [70]]");

    let shader = "assets/minecraft/shaders/core/x.vsh";
    assert_eq!(
        project.read_out(&format!("shaders_1-40/{shader}")).unwrap(),
        "1-40"
    );
    assert_eq!(
        project
            .read_out(&format!("shaders_41-60/{shader}"))
            .unwrap(),
        "41-60"
    );
    assert!(!project.out_exists("shaders_70-80"));
    assert!(!project.out_exists("shaders_70-max"));
    assert_eq!(
        project.read_out("extra_50-69/assets/extra/a.txt").unwrap(),
        "a"
    );
    assert_eq!(
        overlays(&project),
        json!([
            entry("shaders_1-40", 34, 40),
            entry("shaders_41-60", 41, 60),
            entry("extra_50-69", 50, 69),
            entry("modern", 65, 69),
        ])
    );
    // Generators read `pack.mcmeta` as generated from the config alone.
    let seen: Value = serde_json::from_str(&project.read_out("seen.mcmeta").unwrap()).unwrap();
    assert_eq!(
        seen["overlays"]["entries"],
        json!([{ "directory": "modern", "min_format": 65, "max_format": 69 }])
    );
}

#[test]
fn overlapping_ranges_are_listed_in_emit_order() {
    let project = Project::new();
    let expected = json!([
        entry("shaders_55-max", 55, 69),
        entry("shaders_34-69", 34, 69),
        entry("shaders_34-40", 34, 40),
        entry("extra_50-69", 50, 69),
        entry("modern", 65, 69),
    ]);
    for _ in 0..2 {
        build(&project, "[[55], [34, 69], [34, 40], [55]]");
        assert_eq!(overlays(&project), expected);
    }
}

#[test]
fn second_build_replays_overlays_without_changes() {
    let project = Project::new();
    let first = build(&project, "[[41, 60]]");
    assert_eq!(first.generated, 2);
    let mcmeta = project.read_out("pack.mcmeta").unwrap();

    let second = build(&project, "[[41, 60]]");
    assert_eq!(second.generated, 0);
    assert!(
        second.changes.written.is_empty(),
        "{:?}",
        second.changes.written
    );
    assert!(
        second.changes.removed.is_empty(),
        "{:?}",
        second.changes.removed
    );
    assert_eq!(second.output_digest, first.output_digest);
    assert_eq!(project.read_out("pack.mcmeta").unwrap(), mcmeta);
}

#[test]
fn removed_and_changed_overlays_update_pack_metadata() {
    let project = Project::new();
    build(&project, "[[41, 60], [1, 40]]");
    let result = build(&project, "[[30, 45]]");

    assert!(!project.out_exists("shaders_1-40"));
    assert!(!project.out_exists("shaders_41-60"));
    assert!(project.out_exists("shaders_30-45/assets/minecraft/shaders/core/x.vsh"));
    assert!(result.changes.written.contains(&"pack.mcmeta".to_string()));
    assert_eq!(
        overlays(&project),
        json!([
            entry("shaders_30-45", 34, 45),
            entry("extra_50-69", 50, 69),
            entry("modern", 65, 69),
        ])
    );
}

#[test]
fn inverted_range_fails_the_build() {
    let project = Project::new();
    let message = try_build(&project, &config(), "[[60, 41]]")
        .unwrap_err()
        .to_string();
    assert!(message.contains("must not exceed"), "{message}");
}

#[test]
fn configured_directory_collision_fails_the_build() {
    let project = Project::new();
    let mut config = config();
    config.pack.overlays[0].directory = "extra_50-69".into();
    let message = try_build(&project, &config, "[]").unwrap_err().to_string();
    assert!(
        message.contains("also declared in `pack.overlays`"),
        "{message}"
    );

    let project = Project::new();
    project.write_src("extra_50-69/assets/extra/b.txt", "b");
    let message = try_build(&project, &self::config(), "[]")
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("source file `extra_50-69/assets/extra/b.txt`"),
        "{message}"
    );
}
