//! Finds model and texture references in the final pack output that nothing provides.
//!
//! References to the `minecraft` namespace are not checked: the target may be vanilla.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::ObjectStore;
use crate::error::Result;
use crate::util::versioned::{self, Versioned};

use super::output::{OutputContent, OutputSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Kind {
    Model,
    Texture,
}

type References = BTreeSet<(Kind, String)>;

/// A namespaced id, such as `shop:item/coin`.
type Id<'a> = (&'a str, &'a str);

/// The references of every checked file in the last build, so unchanged files are not read again.
#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    /// Keyed by whether the file is a model, then by its content hash.
    files: BTreeMap<(bool, u64), References>,
}

impl Versioned for Cache {
    const VERSION: u32 = 1;

    fn version(&self) -> u32 {
        self.version
    }
}

/// One warning per file and missing target, in path order.
///
/// A target counts as present in the pack root or in any overlay. Files that are not valid JSON
/// are skipped.
pub(super) fn missing(
    output: &OutputSet,
    store: &ObjectStore,
    cache_path: &Path,
) -> Result<Vec<String>> {
    let present: HashSet<&str> = output.files().keys().filter_map(|p| asset(p)).collect();
    let mut sprites = Sprites::default();
    let mut previous = match versioned::load::<Cache>(cache_path) {
        Ok(Some(cache)) => cache.files,
        _ => BTreeMap::new(),
    };
    let mut files = BTreeMap::new();
    let mut checked = Vec::new();
    for (path, content) in output.files() {
        let Some(asset) = asset(path).filter(|asset| asset.ends_with(".json")) else {
            continue;
        };
        let is_model = match directory(asset) {
            Some("models") => true,
            Some("items" | "blockstates") => false,
            Some("atlases") => {
                if let Some(atlas) = parse_json(content, store) {
                    sprites.add(&atlas);
                }
                continue;
            }
            _ => continue,
        };
        let key = (is_model, content.key());
        files.entry(key).or_insert_with(|| {
            previous
                .remove(&key)
                .unwrap_or_else(|| read_references(is_model, content, store))
        });
        checked.push((path, key));
    }

    let mut warnings = Vec::new();
    for (path, key) in checked {
        for (kind, reference) in &files[&key] {
            let id @ (namespace, name) = parse(reference);
            if namespace == "minecraft" {
                continue;
            }
            let (label, target) = match kind {
                Kind::Model => ("model", format!("{namespace}/models/{name}.json")),
                Kind::Texture => ("texture", format!("{namespace}/textures/{name}.png")),
            };
            let found = present.contains(target.as_str())
                || *kind == Kind::Texture && sprites.provide(id, &present);
            if !found {
                warnings.push(format!(
                    "`{path}` uses {label} `{reference}`, but the pack has no `assets/{target}`"
                ));
            }
        }
    }
    let version = Cache::VERSION;
    versioned::save(cache_path, &Cache { version, files })?;
    Ok(warnings)
}

fn parse_json<T: serde::de::DeserializeOwned>(
    content: &OutputContent,
    store: &ObjectStore,
) -> Option<T> {
    serde_json::from_slice(&content.load_bytes(store)?).ok()
}

fn read_references(is_model: bool, content: &OutputContent, store: &ObjectStore) -> References {
    let mut references = BTreeSet::new();
    if is_model {
        if let Some(model) = parse_json::<Model>(content, store) {
            model.references(&mut references);
        }
    } else if let Some(definition) = parse_json::<Value>(content, store) {
        used_models(&definition, &mut references);
    }
    references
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
}

impl Sprites {
    fn add(&mut self, atlas: &Value) {
        for source in atlas["sources"].as_array().into_iter().flatten() {
            let kind = source["type"].as_str().unwrap_or_default();
            match kind.strip_prefix("minecraft:").unwrap_or(kind) {
                "directory" => {
                    if let (Some(directory), Some(prefix)) =
                        (source["source"].as_str(), source["prefix"].as_str())
                    {
                        self.directories
                            .push((directory.to_string(), prefix.to_string()));
                    }
                }
                "single" => self.name(&source["sprite"], ""),
                "unstitch" => {
                    for region in source["regions"].as_array().into_iter().flatten() {
                        self.name(&region["sprite"], "");
                    }
                }
                "paletted_permutations" => {
                    let separator = source["separator"].as_str().unwrap_or("_");
                    let permutations = source["permutations"].as_object();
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

    fn name(&mut self, id: &Value, suffix: &str) {
        if let Some(id) = id.as_str() {
            let (namespace, name) = parse(id);
            self.named.insert(format!("{namespace}:{name}{suffix}"));
        }
    }

    fn provide(&self, (namespace, name): Id<'_>, present: &HashSet<&str>) -> bool {
        self.named.contains(&format!("{namespace}:{name}"))
            || self.directories.iter().any(|(directory, prefix)| {
                name.strip_prefix(prefix.as_str()).is_some_and(|file| {
                    let target = format!("{namespace}/textures/{directory}/{file}.png");
                    present.contains(target.as_str())
                })
            })
    }
}
