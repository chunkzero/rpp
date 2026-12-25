//! Warnings about models and textures the built pack doesn't contain.

mod common;

use std::sync::Arc;

use common::engine::{build, generator_factory};
use common::Project;

fn missing(files: &[(&str, &str)]) -> Vec<String> {
    let project = Project::new();
    for (path, contents) in files {
        project.write_src(path, contents);
    }
    build(&project, vec![]).missing_references
}

#[test]
fn reports_missing_models_and_textures() {
    assert_eq!(
        missing(&[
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
        missing(&[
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
        assert_eq!(build(&project, vec![]).missing_references.len(), 1);
    }
    let result = build(
        &project,
        vec![generator("assets/shop/models/generated.json")],
    );
    assert!(result.missing_references.is_empty());
}
