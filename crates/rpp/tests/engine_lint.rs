//! The built-in lint rules.

mod common;

use std::sync::Arc;

use common::engine::{build, generator_factory};
use common::Project;
use rpp::config::LintLevel;
use rpp::engine::Engine;

/// The messages for a pack of `files` with the given rule levels and ignored globs.
fn lint_with(rules: &[(&str, LintLevel)], ignore: &[&str], files: &[(&str, &str)]) -> Vec<String> {
    let project = Project::new();
    let mut config = project.config();
    config.lint.rules = rules
        .iter()
        .map(|(rule, level)| (rule.to_string(), *level))
        .collect();
    config.lint.ignore = ignore.iter().map(|glob| glob.to_string()).collect();
    for (path, contents) in files {
        project.write_src(path, contents);
    }
    let engine = Engine::builder(config)
        .project_root(project.root())
        .build_engine()
        .unwrap();
    let findings = engine.build().unwrap().lint;
    findings.into_iter().map(|f| f.message).collect()
}

fn lint(files: &[(&str, &str)]) -> Vec<String> {
    lint_with(&[], &[], files)
}

#[test]
fn reports_missing_models_and_textures() {
    assert_eq!(
        lint(&[
            (
                "assets/shop/items/coin.json",
                r#"{"model":{"type":"select","cases":[{"when":"a","model":{"type":"model","model":"shop:item/coin"}}],
                    "fallback":{"type":"special","base":"shop:item/base","model":{"type":"chest"}}}}"#,
            ),
            (
                "assets/shop/models/item/coin.json",
                r##"{"parent":"shop:item/flat","textures":{"a":"shop:item/coin","b":{"sprite":"shop:item/shine"},
                    "c":"#a","d":"minecraft:item/apple","e":"item/apple"}}"##,
            ),
            (
                "assets/shop/blockstates/stand.json",
                r#"{"multipart":[{"when":{"model":"north"},"apply":[{"model":"shop:block/stand"}]}]}"#,
            ),
        ]),
        [
            "`assets/shop/blockstates/stand.json` uses model `shop:block/stand`, but the pack has no `assets/shop/models/block/stand.json`",
            "`assets/shop/items/coin.json` uses model `shop:item/base`, but the pack has no `assets/shop/models/item/base.json`",
            "`assets/shop/models/item/coin.json` uses model `shop:item/flat`, but the pack has no `assets/shop/models/item/flat.json`",
            "`assets/shop/models/item/coin.json` uses texture `shop:item/coin`, but the pack has no `assets/shop/textures/item/coin.png`",
            "`assets/shop/models/item/coin.json` uses texture `shop:item/shine`, but the pack has no `assets/shop/textures/item/shine.png`",
        ]
    );
}

#[test]
fn accepts_overlay_files_and_atlas_sprites() {
    let model = r#"{"textures":{"a":"shop:item/coin","b":"shop:icon/gem","c":"shop:one",
        "d":"shop:left","e":"shop:item/coin_red"}}"#;
    let atlas = r#"{"sources":[
        {"type":"minecraft:directory","source":"icons","prefix":"icon/"},
        {"type":"single","resource":"shop:x","sprite":"shop:one"},
        {"type":"unstitch","resource":"shop:x","regions":[{"sprite":"shop:left"}]},
        {"type":"paletted_permutations","textures":["shop:item/coin"],"permutations":{"red":"shop:red"}}]}"#;
    assert_eq!(
        lint(&[
            ("assets/shop/models/item/coin.json", model),
            ("new/assets/shop/textures/item/coin.png", "png"),
            ("assets/shop/textures/icons/gem.png", "png"),
            ("assets/minecraft/atlases/items.json", atlas),
        ]),
        Vec::<String>::new()
    );
}

#[test]
fn cached_builds_check_generated_files() {
    let project = Project::new();
    let generator = |path: &'static str| {
        Arc::new(generator_factory("gen", move |host| {
            host.emit(path, b"{}".to_vec());
        }))
    };
    project.write_src(
        "assets/shop/models/a.json",
        r#"{"parent":"shop:generated"}"#,
    );
    for _ in 0..2 {
        assert_eq!(build(&project, vec![]).lint.len(), 1);
    }
    let result = build(
        &project,
        vec![generator("assets/shop/models/generated.json")],
    );
    assert!(result.lint.is_empty());
}

#[test]
fn reports_missing_font_textures() {
    let font = r#"{"providers":[
        {"type":"bitmap","file":"shop:font/icons.png"},
        {"type":"minecraft:bitmap","file":"shop:font/logo.png"},
        {"type":"bitmap","file":"font/ascii.png"},
        {"type":"ttf","file":"shop:body.ttf"}]}"#;
    assert_eq!(
        lint(&[
            ("assets/shop/font/ui.json", font),
            ("assets/shop/textures/font/logo.png", "png"),
        ]),
        ["`assets/shop/font/ui.json` uses texture `shop:font/icons`, but the pack has no `assets/shop/textures/font/icons.png`"]
    );
}

#[test]
fn reports_invalid_json() {
    assert_eq!(
        lint(&[
            ("assets/shop/lang/en_us.json", "{\n  \"a\": \"b\",\n}"),
            ("assets/shop/textures/item/a.png.mcmeta", "nope"),
            ("assets/shop/texts/credits.txt", "nope"),
        ]),
        [
            "`assets/shop/lang/en_us.json` is not valid JSON: key must be a string at line 3 column 1",
            "`assets/shop/textures/item/a.png.mcmeta` is not valid JSON: expected ident at line 1 column 2",
        ]
    );
}

#[test]
fn reports_unused_block_and_item_textures() {
    let atlas = r#"{"sources":[
        {"type":"directory","source":"icons","prefix":"icon/"},
        {"type":"single","resource":"shop:item/single"},
        {"type":"paletted_permutations","textures":["shop:item/base"],
            "palette_key":"shop:item/key","permutations":{"red":"shop:item/red"}}]}"#;
    let files = [
        ("assets/minecraft/atlases/items.json", atlas),
        (
            "assets/shop/models/item/coin.json",
            r#"{"textures":{"a":"shop:item/coin","b":"shop:icon/gem"}}"#,
        ),
        (
            "assets/shop/font/ui.json",
            r#"{"providers":[{"type":"bitmap","file":"shop:item/glyph.png"}]}"#,
        ),
        ("assets/shop/textures/item/coin.png", "png"),
        ("assets/shop/textures/item/glyph.png", "png"),
        ("assets/shop/textures/item/single.png", "png"),
        ("assets/shop/textures/item/base.png", "png"),
        ("assets/shop/textures/item/key.png", "png"),
        ("assets/shop/textures/item/red.png", "png"),
        ("assets/shop/textures/icons/gem.png", "png"),
        ("assets/shop/textures/icons/old_gem.png", "png"),
        ("assets/shop/textures/block/old.png", "png"),
        ("assets/shop/textures/gui/panel.png", "png"),
        ("assets/minecraft/textures/item/apple.png", "png"),
        ("new/assets/shop/textures/item/old.png", "png"),
    ];
    assert_eq!(lint(&files), Vec::<String>::new());
    assert_eq!(
        lint_with(&[("unused-texture", LintLevel::Warn)], &[], &files),
        [
            "no model or font in the pack uses `assets/shop/textures/block/old.png`",
            "no model or font in the pack uses `assets/shop/textures/icons/old_gem.png`",
            "no model or font in the pack uses `new/assets/shop/textures/item/old.png`",
        ]
    );
}

#[test]
fn levels_and_ignored_files_select_findings() {
    let files = [
        ("assets/shop/models/a.json", r#"{"parent":"shop:gone"}"#),
        (
            "assets/shop/models/b.json",
            r#"{"textures":{"a":"shop:gone"}}"#,
        ),
        ("assets/shop/models/old/c.json", "nope"),
    ];
    let rules = [
        ("missing-model", LintLevel::Off),
        ("invalid-json", LintLevel::Error),
    ];
    let messages = lint_with(&rules, &[], &files);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages[0].contains("old/c.json"), "errors come first");
    let messages = lint_with(&rules, &["assets/*/models/old/**"], &files);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("models/b.json"));
}

#[test]
fn lint_writes_no_output_and_agrees_with_build() {
    let project = Project::new();
    project.write_src("assets/shop/models/a.json", r#"{"parent":"shop:gone"}"#);
    let engine = Engine::builder(project.config())
        .project_root(project.root())
        .build_engine()
        .unwrap();
    let findings = engine.lint().unwrap();
    assert_eq!(findings.len(), 1);
    assert!(!project.root().join("dist").exists());
    assert_eq!(engine.build().unwrap().lint, findings);
}
