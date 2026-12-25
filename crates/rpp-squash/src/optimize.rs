//! Per-file release optimization and reporting.

use std::collections::BTreeMap;

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::error::{Error, Result};
use crate::file::squash_file;
use crate::options::SquashOptions;

/// xxh3 of the source contents of archived files, by archive path.
pub type EntrySources = BTreeMap<String, u64>;

/// Summary of a [`crate::squash_zip`] run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SquashReport {
    /// Number of files whose archived contents are smaller than the source.
    pub files_optimized: usize,
    /// Number of files left out of the archive by `strip` globs.
    pub files_stripped: usize,
    /// Total bytes of optimized files before optimization.
    pub bytes_before: u64,
    /// Total bytes of optimized files after optimization.
    pub bytes_after: u64,
    /// Recoverable warnings (e.g. invalid JSON passed through).
    pub warnings: Vec<String>,
    /// The archived files a later run can reuse. Files with warnings are left out, so
    /// that the warnings repeat.
    pub sources: EntrySources,
}

impl SquashReport {
    pub(crate) fn record(&mut self, path: String, outcome: Outcome) {
        if let Some(source) = outcome.source.filter(|_| outcome.warnings.is_empty()) {
            self.sources.insert(path, source);
        }
        self.warnings.extend(outcome.warnings);
        if let Some((before, after)) = outcome.sizes {
            self.files_optimized += 1;
            self.bytes_before += before;
            self.bytes_after += after;
        }
    }
}

/// Outcome of optimizing one file.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Sizes before and after, when the contents shrank.
    sizes: Option<(u64, u64)>,
    /// xxh3 of the source contents.
    source: Option<u64>,
    warnings: Vec<String>,
}

impl Outcome {
    /// The outcome of archiving `before` source bytes as `after` bytes.
    pub(crate) fn new(source: u64, before: u64, after: u64) -> Self {
        Self {
            sizes: (after < before).then_some((before, after)),
            source: Some(source),
            warnings: Vec::new(),
        }
    }
}

/// Return what to archive for the file `path`: the optimized bytes when strictly smaller,
/// otherwise `contents`. `source` is the xxh3 of `contents`.
pub(crate) fn optimize(
    path: &str,
    contents: Vec<u8>,
    source: u64,
    opts: &SquashOptions,
) -> (Vec<u8>, Outcome) {
    let mut warnings = Vec::new();
    let before = contents.len() as u64;
    let archived = squash_file(path, &contents, opts, &mut warnings).unwrap_or(contents);
    let outcome = Outcome {
        warnings,
        ..Outcome::new(source, before, archived.len() as u64)
    };
    (archived, outcome)
}

pub(crate) fn build_glob_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|source| Error::InvalidGlob {
            pattern: pattern.clone(),
            source,
        })?;
        builder.add(glob);
    }
    builder.build().map_err(|source| Error::InvalidGlob {
        pattern: patterns.join(", "),
        source,
    })
}
