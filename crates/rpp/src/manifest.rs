//! Plugin manifest: `rpp.json` parsing and validation (spec §2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::{Prerelease, Version, VersionReq};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::util::glob;
use crate::util::path::validate_relative;

/// The plugin id grammar, also used for package, component and discover names.
pub(crate) const ID_GRAMMAR: &str = "^[a-z0-9][a-z0-9_-]*$";

/// Whether `name` matches [`ID_GRAMMAR`].
pub(crate) fn is_valid_id(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// The modules a plugin exposes under `name`, as `(specifier, module)`: `plugin:<name>` for
/// its `config` module and `plugin:<name>/<subpath>` for each of its `exports`.
pub fn plugin_modules<'a>(
    name: &str,
    config: Option<&'a str>,
    exports: &'a BTreeMap<String, String>,
) -> Vec<(String, &'a str)> {
    config
        .map(|config| (format!("plugin:{name}"), config))
        .into_iter()
        .chain(
            exports
                .iter()
                .map(|(subpath, module)| (format!("plugin:{name}/{subpath}"), module.as_str())),
        )
        .collect()
}

/// A validated `rpp.json` manifest.
#[derive(Debug, Clone)]
pub struct PluginManifest {
    /// Unique plugin id (`^[a-z0-9][a-z0-9_-]*$`).
    pub id: String,
    /// Semantic version.
    pub version: Version,
    /// Optional description.
    pub description: Option<String>,
    /// Entry module (relative to plugin root); defaults to `src/plugin.ts`.
    pub entry: String,
    /// Named WASM components callable by the plugin.
    pub components: BTreeMap<String, ComponentManifest>,
    /// Config module (relative to the plugin root) whose default export is the
    /// plugin's config factory.
    pub config: Option<String>,
    /// Extra modules by subpath (`raw` for the `./raw` key), relative to the plugin root.
    pub exports: BTreeMap<String, String>,
    /// Required rpp version range.
    pub rpp: Option<VersionReq>,
    /// Entry discovery patterns by name, relative to the pack source directory.
    pub discover: BTreeMap<String, String>,
    /// Pack-path globs of files this plugin's generator may emit over or remove even when
    /// another source or plugin owns them.
    pub overrides: Vec<String>,
}

/// One named component library shipped in a plugin package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentManifest {
    /// Component binary path relative to the plugin package.
    pub module: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJsonManifest {
    name: String,
    version: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    rpp: Option<String>,
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    exports: BTreeMap<String, String>,
    #[serde(default)]
    components: BTreeMap<String, String>,
    #[serde(default)]
    discover: BTreeMap<String, String>,
    #[serde(default)]
    overrides: Vec<String>,
    #[serde(default)]
    #[allow(dead_code)]
    dependencies: Option<serde::de::IgnoredAny>,
}

type Check<T> = std::result::Result<T, String>;

fn validate_id(field: &str, name: &str) -> Check<()> {
    if is_valid_id(name) {
        Ok(())
    } else {
        Err(format!("{field} `{name}` must match {ID_GRAMMAR}"))
    }
}

fn parse_version(version: &str) -> Check<Version> {
    Version::parse(version).map_err(|e| format!("`version` `{version}` is not valid semver: {e}"))
}

fn parse_rpp(req: Option<&str>) -> Check<Option<VersionReq>> {
    req.map(|req| {
        VersionReq::parse(req)
            .map_err(|e| format!("`rpp` `{req}` is not a valid version range: {e}"))
    })
    .transpose()
}

/// Whether `entry` names a module the JavaScript runtime can load.
fn is_script_entry(entry: &str) -> bool {
    [".ts", ".mts", ".js", ".mjs"]
        .iter()
        .any(|ext| entry.ends_with(ext))
}

fn validate_entry(entry: &str) -> Check<()> {
    validate_relative(entry).map_err(|m| format!("invalid `entry`: {m}"))?;
    if entry.ends_with(".lua") {
        return Err(format!(
            "`entry` `{entry}` is a Lua script; Lua plugins are no longer supported, \
             write the entry as a TypeScript module; see {}",
            crate::MIGRATION_GUIDE
        ));
    }
    if !is_script_entry(entry) {
        return Err(format!(
            "`entry` `{entry}` must be a .ts, .mts, .js or .mjs file"
        ));
    }
    Ok(())
}

fn parse_components(raw: BTreeMap<String, String>) -> Check<BTreeMap<String, ComponentManifest>> {
    raw.into_iter()
        .map(|(name, module)| {
            validate_id("component name", &name)?;
            validate_relative(&module)
                .map_err(|m| format!("invalid module for component `{name}`: {m}"))?;
            Ok((name, ComponentManifest { module }))
        })
        .collect()
}

fn parse_exports(raw: BTreeMap<String, String>) -> Check<BTreeMap<String, String>> {
    raw.into_iter()
        .map(|(key, module)| {
            let subpath = key
                .strip_prefix("./")
                .filter(|subpath| validate_relative(subpath).is_ok())
                .ok_or_else(|| {
                    format!("`exports` key `{key}` must be `./` followed by a relative path")
                })?;
            validate_relative(&module).map_err(|m| format!("invalid module for `{key}`: {m}"))?;
            Ok((subpath.to_string(), module))
        })
        .collect()
}

fn validate_discover(discover: &BTreeMap<String, String>) -> Check<()> {
    for (name, pattern) in discover {
        validate_id("discover name", name)?;
        validate_relative(pattern)
            .and_then(|()| glob::compile(pattern).map(drop))
            .map_err(|m| format!("invalid pattern for discover `{name}`: {m}"))?;
    }
    Ok(())
}

fn validate_overrides(overrides: &[String]) -> Check<()> {
    for pattern in overrides {
        validate_relative(pattern)
            .and_then(|()| glob::compile(pattern).map(drop))
            .map_err(|m| format!("invalid `overrides` pattern: {m}"))?;
    }
    Ok(())
}

impl PluginManifest {
    /// Parse and validate an `rpp.json` package manifest, attributing errors to `path`.
    ///
    /// ```json
    /// {
    ///   "name": "window",
    ///   "version": "0.1.0",
    ///   "description": "…",
    ///   "rpp": ">=0.2",
    ///   "entry": "src/plugin.ts",
    ///   "config": "src/config.ts",
    ///   "exports": { "./raw": "src/raw.ts" },
    ///   "components": { "compiler": "window.wasm" },
    ///   "discover": { "windows": "*/window/**/window.ts" }
    /// }
    /// ```
    ///
    /// `discover` maps names (same grammar) to one glob each, relative to the pack source
    /// directory. `name` becomes [`PluginManifest::id`] (same grammar). `entry` defaults to
    /// `src/plugin.ts` and must be a JavaScript entry; `entry`, `config`, `exports` and
    /// component paths must be relative, and `exports` keys start with `./`. `rpp` is a version requirement checked by
    /// [`PluginManifest::load`]. Unknown keys are rejected, except `dependencies`, which is
    /// ignored.
    pub fn parse_json(text: &str, path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        Self::from_raw(text).map_err(|message| Error::Manifest { path, message })
    }

    fn from_raw(text: &str) -> Check<Self> {
        let raw: RawJsonManifest = serde_json::from_str(text).map_err(|e| e.to_string())?;
        validate_id("`name`", &raw.name)?;
        let version = parse_version(&raw.version)?;
        let rpp = parse_rpp(raw.rpp.as_deref())?;
        let entry = raw.entry.unwrap_or_else(|| "src/plugin.ts".to_string());
        validate_entry(&entry)?;
        if let Some(config) = &raw.config {
            validate_relative(config).map_err(|m| format!("invalid `config`: {m}"))?;
        }
        let exports = parse_exports(raw.exports)?;
        let components = parse_components(raw.components)?;
        validate_discover(&raw.discover)?;
        validate_overrides(&raw.overrides)?;
        Ok(PluginManifest {
            id: raw.name,
            version,
            description: raw.description,
            entry,
            components,
            config: raw.config,
            exports,
            rpp,
            discover: raw.discover,
            overrides: raw.overrides,
        })
    }

    /// Load and validate `dir/rpp.json`. A directory with only a legacy `plugin.toml` is rejected
    /// with a pointer to [`crate::MIGRATION_GUIDE`].
    pub fn load(dir: impl AsRef<Path>) -> Result<Self> {
        Self::load_with_source(dir.as_ref()).map(|(manifest, _)| manifest)
    }

    /// Like [`PluginManifest::load`], also returning the manifest text.
    pub(crate) fn load_with_source(dir: &Path) -> Result<(Self, String)> {
        let path = dir.join("rpp.json");
        if !path.is_file() {
            let legacy = dir.join("plugin.toml");
            if legacy.is_file() {
                return Err(Error::Manifest {
                    path: legacy,
                    message: format!(
                        "`plugin.toml` plugins (Lua) are no longer supported; add `rpp.json` \
                         with a TypeScript entry; see {}",
                        crate::MIGRATION_GUIDE
                    ),
                });
            }
        }
        let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        let manifest = Self::parse_json(&text, path.clone())?;
        if let Some(req) = &manifest.rpp {
            let running = Version::parse(crate::VERSION).expect("rpp version");
            if !accepts_rpp(req, &running) {
                return Err(Error::Manifest {
                    path,
                    message: format!(
                        "requires rpp `{req}`, but the running rpp is {running}; install a \
                         matching rpp (with mise, a stale `mise.lock` can hold back `latest`: \
                         run `mise upgrade`)"
                    ),
                });
            }
        }
        Ok((manifest, text))
    }
}

/// Whether `range` accepts the rpp version `rpp`.
///
/// Pre-releases compare by their full version when `range` names one of the same release and
/// channel (`nightly`, `alpha`). Otherwise the suffix of `rpp` is ignored: `0.2.0-alpha.1`
/// satisfies `>=0.2`, and channels have no order between them.
fn accepts_rpp(range: &VersionReq, rpp: &Version) -> bool {
    let channel = |pre: &Prerelease| pre.split('.').next().unwrap_or_default().to_owned();
    let comparable = !rpp.pre.is_empty()
        && range.comparators.iter().any(|c| {
            (c.major, c.minor, c.patch) == (rpp.major, Some(rpp.minor), Some(rpp.patch))
                && channel(&c.pre) == channel(&rpp.pre)
        });
    if comparable {
        range.matches(rpp)
    } else {
        range.matches(&Version::new(rpp.major, rpp.minor, rpp.patch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpp_requirement_compares_prereleases_of_one_channel() {
        for (range, running, accepted) in [
            (
                ">=0.1.0-nightly.20261008133812",
                "0.1.0-nightly.20261004062300.ge282f11816cd",
                false,
            ),
            (
                ">=0.1.0-nightly.20261008133812",
                "0.1.0-nightly.20261008133812.gabc",
                true,
            ),
            (
                ">=0.1.0-nightly.20261008133812",
                "0.1.0-nightly.20261225041700.gabc",
                true,
            ),
            (">=0.1.0-nightly.20261008133812", "0.1.0-alpha.0", true),
            (">=0.1.0-nightly.20261008133812", "0.1.0", true),
            (
                ">=0.1.0-nightly.20261008133812",
                "0.2.0-nightly.20270101000000.gabc",
                true,
            ),
            (
                ">=0.2.0-nightly.20270101000000",
                "0.1.0-nightly.20261225041700.gabc",
                false,
            ),
            (">=0.1", "0.1.0-nightly.20261004062300.gabc", true),
        ] {
            let range_req = VersionReq::parse(range).unwrap();
            let version = Version::parse(running).unwrap();
            assert_eq!(
                accepts_rpp(&range_req, &version),
                accepted,
                "{range} with {running}"
            );
        }
    }

    #[test]
    fn parses_json_manifest() {
        let m = PluginManifest::parse_json(
            r#"{"name":"window","version":"0.1.0","rpp":">=0.2","config":"src/config.ts",
                "components":{"compiler":"window.wasm"},"dependencies":{"x":"^1"}}"#,
            "rpp.json",
        )
        .unwrap();
        assert_eq!(m.id, "window");
        assert_eq!(m.entry, "src/plugin.ts");
        assert_eq!(m.config.as_deref(), Some("src/config.ts"));
        assert_eq!(m.components["compiler"].module, "window.wasm");
    }

    #[test]
    fn exports_become_plugin_subpaths() {
        let m = PluginManifest::parse_json(
            r#"{"name":"window","version":"1.0.0","config":"src/config.ts",
                "exports":{"./raw":"src/raw.ts","./a/b":"src/b.ts"}}"#,
            "rpp.json",
        )
        .unwrap();
        assert_eq!(
            plugin_modules("window", m.config.as_deref(), &m.exports),
            [
                ("plugin:window".to_string(), "src/config.ts"),
                ("plugin:window/a/b".to_string(), "src/b.ts"),
                ("plugin:window/raw".to_string(), "src/raw.ts"),
            ]
        );
        for exports in [
            r#"{"raw":"a.ts"}"#,
            r#"{"./":"a.ts"}"#,
            r#"{".":"a.ts"}"#,
            r#"{"./../x":"a.ts"}"#,
            r#"{"./raw":"../a.ts"}"#,
        ] {
            let text = format!(r#"{{"name":"x","version":"1.0.0","exports":{exports}}}"#);
            let err = PluginManifest::parse_json(&text, "rpp.json").unwrap_err();
            assert!(matches!(err, Error::Manifest { .. }), "{exports}");
        }
    }

    #[test]
    fn parses_json_discover() {
        let m = PluginManifest::parse_json(
            r#"{"name":"x","version":"1.0.0","discover":{"windows":"*/window/**/window.ts"}}"#,
            "rpp.json",
        )
        .unwrap();
        assert_eq!(m.discover["windows"], "*/window/**/window.ts");
        let m = PluginManifest::parse_json(r#"{"name":"x","version":"1.0.0"}"#, "rpp.json");
        assert!(m.unwrap().discover.is_empty());
    }

    #[test]
    fn rejects_invalid_discover() {
        for discover in [
            r#"{"Bad":"a/*.ts"}"#,
            r#"{"w":""}"#,
            r#"{"w":"../a/*.ts"}"#,
            r#"{"w":"/abs/*.ts"}"#,
            r#"{"w":"a/[.ts"}"#,
            r#"{"w":["a/*.ts"]}"#,
        ] {
            let text = format!(r#"{{"name":"x","version":"1.0.0","discover":{discover}}}"#);
            let err = PluginManifest::parse_json(&text, "rpp.json").unwrap_err();
            assert!(matches!(err, Error::Manifest { .. }), "{discover}");
        }
    }

    #[test]
    fn parses_json_overrides() {
        let m = PluginManifest::parse_json(
            r#"{"name":"x","version":"1.0.0","overrides":["assets/*/textures/**"]}"#,
            "rpp.json",
        )
        .unwrap();
        assert_eq!(m.overrides, ["assets/*/textures/**"]);
    }

    #[test]
    fn rejects_invalid_overrides() {
        for overrides in [r#"["../a"]"#, r#"["/abs/**"]"#, r#"["a/["]"#, r#"[""]"#] {
            let text = format!(r#"{{"name":"x","version":"1.0.0","overrides":{overrides}}}"#);
            let err = PluginManifest::parse_json(&text, "rpp.json").unwrap_err();
            assert!(matches!(err, Error::Manifest { .. }), "{overrides}");
        }
    }

    #[test]
    fn load_rejects_unmatched_rpp_requirement() {
        let dir = tempfile::tempdir().unwrap();
        let write = |req: &str| {
            std::fs::write(
                dir.path().join("rpp.json"),
                format!(r#"{{"name":"x","version":"1.0.0","rpp":"{req}"}}"#),
            )
            .unwrap();
        };
        write(">=0.1");
        PluginManifest::load(dir.path()).unwrap();
        write(">=99");
        let err = PluginManifest::load(dir.path()).unwrap_err().to_string();
        assert!(
            err.contains(">=99") && err.contains(crate::VERSION),
            "{err}"
        );
    }

    #[test]
    fn rejects_invalid_json_manifests() {
        for text in [
            r#"{"name":"x","version":"1.0.0","bogus":1}"#,
            r#"{"name":"X","version":"1.0.0"}"#,
            r#"{"name":"x","version":"1.0.0","rpp":"nope"}"#,
            r#"{"name":"x","version":"1.0.0","entry":"../a.ts"}"#,
            r#"{"name":"x","version":"1.0.0","components":{"c":"/abs.wasm"}}"#,
        ] {
            let err = PluginManifest::parse_json(text, "rpp.json").unwrap_err();
            assert!(matches!(err, Error::Manifest { .. }), "{text}");
        }
    }

    #[test]
    fn plugin_toml_only_dir_is_rejected_with_guide() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("plugin.toml"),
            "[plugin]\nid = \"x\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        let err = PluginManifest::load(dir.path()).unwrap_err().to_string();
        assert!(err.contains("plugin.toml"), "{err}");
        assert!(err.ends_with(crate::MIGRATION_GUIDE), "{err}");
    }

    #[test]
    fn lua_entry_in_rpp_json_is_rejected_with_guide() {
        let err = PluginManifest::parse_json(
            r#"{"name":"x","version":"1.0.0","entry":"init.lua"}"#,
            "rpp.json",
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Lua"), "{err}");
        assert!(err.ends_with(crate::MIGRATION_GUIDE), "{err}");
    }
}
