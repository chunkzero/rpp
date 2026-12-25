//! Pack overlays emitted by generators and their `pack.mcmeta` entries.

use crate::cache::OverlayRecord;
use crate::config::{is_overlay_directory, validate_format, FormatRange, OverlayConfig};
use crate::error::{Error, Result};

use super::output::OutputContent;
use super::session::BuildSession;

/// The overlay `plugin` emits into for `requested`, with its range clipped to the pack's, or
/// `None` when the ranges do not overlap.
///
/// The directory is `<plugin>_<min>-<max>` from the requested range, so it does not change
/// with the pack's range. Plugin ids cannot contain the `_<n>-<n>` suffix ambiguously, so two
/// plugins never share a directory.
pub(super) fn plan(
    plugin: &str,
    requested: FormatRange,
    pack: FormatRange,
) -> std::result::Result<Option<OverlayRecord>, String> {
    validate_format(requested, "format")?;
    let directory = format!("{plugin}_{}-{}", requested.min, requested.max);
    if !is_overlay_directory(&directory) {
        return Err(format!("`{directory}` is not a valid overlay directory"));
    }
    let (min, max) = (requested.min.max(pack.min), requested.max.min(pack.max));
    Ok((min <= max).then_some(OverlayRecord {
        directory,
        min,
        max,
    }))
}

impl BuildSession<'_> {
    /// Regenerate `pack.mcmeta` with the overlays generators emitted into that still hold
    /// files, in plugin order and then by range, ahead of the configured overlays.
    ///
    /// Generators that ran earlier in the build read `pack.mcmeta` without these entries.
    pub(super) fn insert_plugin_overlays(&mut self) -> Result<()> {
        let pack = &self.engine.config.pack;
        let mut entries = Vec::new();
        for factory in self.engine.factories.iter() {
            let Some(entry) = self.manifest.generators.get(factory.id()) else {
                continue;
            };
            let mut overlays = entry
                .overlays
                .iter()
                .filter(|overlay| self.output.has_files_under(&overlay.directory))
                .collect::<Vec<_>>();
            overlays.sort_by_key(|overlay| (overlay.min, overlay.max, &overlay.directory));
            for overlay in overlays {
                let directory = &overlay.directory;
                let fail = |message: String| Error::Generator {
                    plugin: factory.id().to_string(),
                    message,
                };
                if pack.overlays.iter().any(|own| &own.directory == directory) {
                    return Err(fail(format!(
                        "overlay directory `{directory}` is also declared in `pack.overlays`"
                    )));
                }
                let prefix = format!("{directory}/");
                if let Some(source) = self
                    .source_files
                    .iter()
                    .find(|rel| rel.starts_with(&prefix))
                {
                    return Err(fail(format!(
                        "overlay directory `{directory}` also holds source file `{source}`"
                    )));
                }
                entries.push(OverlayConfig {
                    directory: directory.clone(),
                    format: FormatRange {
                        min: overlay.min,
                        max: overlay.max,
                    },
                });
            }
        }
        if entries.is_empty() {
            return Ok(());
        }
        let object = self.store.put(&pack.mcmeta_with(&entries))?;
        self.output
            .replace_config("pack.mcmeta", OutputContent::Object(object))
            .map_err(|owner| {
                Error::Build(format!(
                    "cannot add plugin overlays to `pack.mcmeta`: it was replaced by {owner}"
                ))
            })
    }
}
