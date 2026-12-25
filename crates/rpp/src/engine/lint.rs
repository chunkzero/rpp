//! Built-in checks of the final pack output.
//!
//! References to the `minecraft` namespace are not checked: the target may be vanilla.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::ObjectStore;
use crate::config::{LintConfig, LintLevel, LintRule};
use crate::error::{Error, Result};
use crate::util::glob::GlobSet;
use crate::util::versioned::{self, Versioned};

use super::output::{OutputContent, OutputSet};
use super::result::LintFinding;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Kind {
    Model,
    Texture,
}

type References = BTreeSet<(Kind, String)>;

/// A namespaced id, such as `shop:item/coin`.
type Id<'a> = (&'a str, &'a str);

/// How a JSON file names other files.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Format {
    Model,
    /// A blockstate or item definition.
    Definition,
    Font,
    Other,
}

/// What the rules need to know about one JSON file.
#[derive(Serialize, Deserialize)]
struct Facts {
    /// Why the file is not valid JSON.
    invalid: Option<String>,
    references: References,
}

/// The facts of every JSON file in the last build, so unchanged files are not read again.
#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: BTreeMap<(Format, u64), Facts>,
}

impl Versioned for Cache {
    const VERSION: u32 = 1;

    fn version(&self) -> u32 {
        self.version
    }
}

/// The findings of every enabled rule: errors first, then by path.
///
/// A target counts as present in the pack root or in any overlay.
pub(super) fn check(
    config: &LintConfig,
    output: &OutputSet,
    store: &ObjectStore,
    cache_path: &Path,
) -> Result<Vec<LintFinding>> {
    if LintRule::ALL
        .iter()
        .all(|rule| config.level(*rule) == LintLevel::Off)
    {
        return Ok(Vec::new());
    }
    let ignored = GlobSet::new(&config.ignore).map_err(Error::Build)?;
    let present: HashSet<&str> = output.files().keys().filter_map(|p| asset(p)).collect();
    let mut sprites = Sprites::default();
    let mut previous = match versioned::load::<Cache>(cache_path) {
        Ok(Some(cache)) => cache.files,
        _ => BTreeMap::new(),
    };
    let mut files = BTreeMap::new();
    let mut checked = Vec::new();
    for (path, content) in output.files() {
        let json = path.ends_with(".json");
        if !json && !path.ends_with(".mcmeta") {
            continue;
        }
        let asset = asset(path).filter(|_| json);
        let format = match asset.and_then(directory) {
            Some("models") => Format::Model,
            Some("items" | "blockstates") => Format::Definition,
            Some("font") => Format::Font,
            _ => Format::Other,
        };
        if let Some(asset) = asset.filter(|asset| directory(asset) == Some("atlases")) {
            if let Some(atlas) = parse_json(content, store) {
                sprites.add(asset, &atlas);
            }
        }
        let key = (format, content.key());
        files.entry(key).or_insert_with(|| {
            previous
                .remove(&key)
                .unwrap_or_else(|| read_facts(format, content, store))
        });
        checked.push((path, key));
    }

    let mut findings = Vec::new();
    let mut report = |rule, path: &str, message| {
        let level = config.level(rule);
        if level != LintLevel::Off && !ignored.is_match(path) {
            findings.push(LintFinding {
                rule,
                level,
                path: path.to_owned(),
                message,
            });
        }
    };
    for (path, key) in &checked {
        let facts = &files[key];
        if let Some(error) = &facts.invalid {
            let message = format!("`{path}` is not valid JSON: {error}");
            report(LintRule::InvalidJson, path, message);
        }
        for (kind, reference) in &facts.references {
            let id @ (namespace, name) = parse(reference);
            if namespace == "minecraft" {
                continue;
            }
            let (rule, label, target, found) = match kind {
                Kind::Model => {
                    let target = format!("{namespace}/models/{name}.json");
                    let found = present.contains(target.as_str());
                    (LintRule::MissingModel, "model", target, found)
                }
                Kind::Texture => {
                    let target = texture_file(id);
                    let found = present.contains(target.as_str()) || sprites.provide(id, &present);
                    (LintRule::MissingTexture, "texture", target, found)
                }
            };
            if !found {
                let message = format!(
                    "`{path}` uses {label} `{reference}`, but the pack has no `assets/{target}`"
                );
                report(rule, path, message);
            }
        }
    }
    if config.level(LintRule::UnusedTexture) != LintLevel::Off {
        let references = checked.iter().flat_map(|(_, key)| &files[key].references);
        let used = sprites.used(references);
        for path in output.files().keys() {
            if asset(path).is_some_and(|asset| sprites.stitches(asset) && !used.contains(asset)) {
                let message = format!("no model or font in the pack uses `{path}`");
                report(LintRule::UnusedTexture, path, message);
            }
        }
    }
    findings.sort_by(|a, b| b.level.cmp(&a.level).then_with(|| a.path.cmp(&b.path)));

    let version = Cache::VERSION;
    versioned::save(cache_path, &Cache { version, files })?;
    Ok(findings)
}

/// The path of a texture below `assets/`.
fn texture_file((namespace, name): Id<'_>) -> String {
    format!("{namespace}/textures/{name}.png")
}

fn parse_json<T: serde::de::DeserializeOwned>(
    content: &OutputContent,
    store: &ObjectStore,
) -> Option<T> {
    serde_json::from_slice(&content.load_bytes(store)?).ok()
}

fn read_facts(format: Format, content: &OutputContent, store: &ObjectStore) -> Facts {
    let mut facts = Facts {
        invalid: None,
        references: BTreeSet::new(),
    };
    let Some(bytes) = content.load_bytes(store) else {
        return facts;
    };
    if let Err(error) = serde_json::from_slice::<IgnoredAny>(&bytes) {
        facts.invalid = Some(error.to_string());
        return facts;
    }
    let references = &mut facts.references;
    match format {
        Format::Model => {
            if let Ok(model) = serde_json::from_slice::<Model>(&bytes) {
                model.references(references);
            }
        }
        Format::Definition => {
            if let Ok(definition) = serde_json::from_slice(&bytes) {
                used_models(&definition, references);
            }
        }
        Format::Font => {
            if let Ok(font) = serde_json::from_slice::<Value>(&bytes) {
                font_textures(&font, references);
            }
        }
        Format::Other => {}
    }
    facts
}

/// The textures of a font's bitmap providers.
fn font_textures(font: &Value, references: &mut References) {
    for provider in font["providers"].as_array().into_iter().flatten() {
        let kind = provider["type"].as_str().unwrap_or_default();
        if kind.strip_prefix("minecraft:").unwrap_or(kind) == "bitmap" {
            let file = provider["file"].as_str();
            if let Some(texture) = file.and_then(|file| file.strip_suffix(".png")) {
                references.insert((Kind::Texture, texture.to_owned()));
            }
        }
    }
}

/// The part of an output path after `assets/`, in the pack root or in an overlay.
fn asset(path: &str) -> Option<&str> {
    path.strip_prefix("assets/")
        .or_else(|| path.split_once('/')?.1.strip_prefix("assets/"))
}

/// The directory below the namespace, such as `models`.
fn directory(asset: &str) -> Option<&str> {
    asset.split('/').nth(1)
}

fn parse(id: &str) -> Id<'_> {
    let (namespace, name) = id.split_once(':').unwrap_or(("", id));
    if namespace.is_empty() {
        ("minecraft", name)
    } else {
        (namespace, name)
    }
}

/// The parts of a model that name other files; geometry is skipped.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Model {
    parent: Value,
    textures: Value,
    /// Item model overrides from before item definitions.
    overrides: Value,
}

impl Model {
    /// `#name` texture variables are resolved by the game across parents, so they are skipped.
    fn references(&self, references: &mut References) {
        if let Some(parent) = self.parent.as_str() {
            references.insert((Kind::Model, parent.to_string()));
        }
        let textures = self.textures.as_object().into_iter().flatten();
        for texture in textures.filter_map(|(_, value)| value.as_str().or(value["sprite"].as_str()))
        {
            if !texture.starts_with('#') {
                references.insert((Kind::Texture, texture.to_string()));
            }
        }
        used_models(&self.overrides, references);
    }
}

/// Every model named by a blockstate or item definition: `model` strings, and the `base` of
/// special item models.
fn used_models(value: &Value, references: &mut References) {
    match value {
        Value::Array(values) => {
            for value in values {
                used_models(value, references);
            }
        }
        Value::Object(fields) => {
            for (name, value) in fields {
                match (name.as_str(), value) {
                    ("model" | "base", Value::String(id)) => {
                        references.insert((Kind::Model, id.clone()));
                    }
                    // Block state conditions, whose keys are arbitrary property names.
                    ("when", Value::Object(_)) => {}
                    _ => used_models(value, references),
                }
            }
        }
        _ => {}
    }
}

/// Textures that atlas sources provide under another id than their file path.
#[derive(Default)]
struct Sprites {
    /// `namespace:name` ids of individually defined sprites.
    named: HashSet<String>,
    /// `source` directories and the `prefix` their sprites get.
    directories: Vec<(String, String)>,
    /// The `source` directories of the block and item atlases, whose sprites only models use.
    model_directories: Vec<String>,
    /// Textures that individually defined sprites are made from.
    sources: Vec<String>,
}

impl Sprites {
    /// Add the atlas file `asset`, a path below `assets/`.
    fn add(&mut self, asset: &str, atlas: &Value) {
        let for_models = matches!(
            asset,
            "minecraft/atlases/blocks.json" | "minecraft/atlases/items.json"
        );
        for source in atlas["sources"].as_array().into_iter().flatten() {
            let kind = source["type"].as_str().unwrap_or_default();
            match kind.strip_prefix("minecraft:").unwrap_or(kind) {
                "directory" => {
                    if let (Some(directory), Some(prefix)) =
                        (source["source"].as_str(), source["prefix"].as_str())
                    {
                        self.directories
                            .push((directory.to_string(), prefix.to_string()));
                        if for_models {
                            self.model_directories.push(directory.to_string());
                        }
                    }
                }
                "single" => {
                    self.source(&source["resource"]);
                    self.name(&source["sprite"], "");
                }
                "unstitch" => {
                    self.source(&source["resource"]);
                    for region in source["regions"].as_array().into_iter().flatten() {
                        self.name(&region["sprite"], "");
                    }
                }
                "paletted_permutations" => {
                    let separator = source["separator"].as_str().unwrap_or("_");
                    let permutations = source["permutations"].as_object();
                    self.source(&source["palette_key"]);
                    for palette in permutations.into_iter().flat_map(|map| map.values()) {
                        self.source(palette);
                    }
                    for texture in source["textures"].as_array().into_iter().flatten() {
                        self.source(texture);
                    }
                    for (permutation, _) in permutations.into_iter().flatten() {
                        for texture in source["textures"].as_array().into_iter().flatten() {
                            self.name(texture, &format!("{separator}{permutation}"));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn source(&mut self, id: &Value) {
        if let Some(id) = id.as_str() {
            self.sources.push(texture_file(parse(id)));
        }
    }

    /// Whether the texture `asset`, a path below `assets/`, is in the block or item atlas
    /// because of its directory. Vanilla stitches `block/` and `item/`.
    fn stitches(&self, asset: &str) -> bool {
        let Some((namespace, file)) = asset.split_once("/textures/") else {
            return false;
        };
        let stitched = |directory: &str| {
            file.strip_prefix(directory)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        namespace != "minecraft"
            && file.ends_with(".png")
            && (["block", "item"].into_iter().any(stitched)
                || self.model_directories.iter().any(|dir| stitched(dir)))
    }

    /// The texture files, as paths below `assets/`, that `references` and atlases use.
    fn used<'a>(&self, references: impl Iterator<Item = &'a (Kind, String)>) -> HashSet<String> {
        let mut used: HashSet<String> = self.sources.iter().cloned().collect();
        for (kind, reference) in references {
            if *kind == Kind::Texture {
                let id = parse(reference);
                used.insert(texture_file(id));
                used.extend(self.directory_files(id));
            }
        }
        used
    }

    /// The files that directory sources would take the sprite `(namespace, name)` from.
    fn directory_files<'a>(
        &'a self,
        (namespace, name): Id<'a>,
    ) -> impl Iterator<Item = String> + 'a {
        self.directories
            .iter()
            .filter_map(move |(directory, prefix)| {
                let file = name.strip_prefix(prefix.as_str())?;
                Some(texture_file((namespace, &format!("{directory}/{file}"))))
            })
    }

    fn name(&mut self, id: &Value, suffix: &str) {
        if let Some(id) = id.as_str() {
            let (namespace, name) = parse(id);
            self.named.insert(format!("{namespace}:{name}{suffix}"));
        }
    }

    fn provide(&self, id @ (namespace, name): Id<'_>, present: &HashSet<&str>) -> bool {
        self.named.contains(&format!("{namespace}:{name}"))
            || self
                .directory_files(id)
                .any(|file| present.contains(file.as_str()))
    }
}
