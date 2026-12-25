//! Build result types reported to consumers (dev server, squash).

use std::path::PathBuf;
use std::time::Duration;

use crate::config::LintLevel;

/// What changed on disk during a build.
///
/// Consumers (the dev server, incremental squash) use this to do minimal work.
#[derive(Debug, Clone, Default)]
pub struct ChangeReport {
    /// Output-relative paths written or overwritten this build.
    pub written: Vec<String>,
    /// Output-relative paths removed because they became stale.
    pub removed: Vec<String>,
    /// Generated non-pack artifacts written or overwritten.
    pub external: ExternalChangeReport,
}

/// Changes to explicitly declared external output roots.
#[derive(Debug, Clone, Default)]
pub struct ExternalChangeReport {
    /// Absolute paths written or overwritten.
    pub written: Vec<PathBuf>,
    /// Absolute stale paths removed.
    pub removed: Vec<PathBuf>,
}

/// One problem a lint rule found in the built pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintFinding {
    /// The rule that found it: a built-in name, or `<plugin>/<rule>`.
    pub rule: String,
    /// The rule's level, never [`LintLevel::Off`].
    pub level: LintLevel,
    /// The pack file it is about.
    pub path: String,
    /// The problem, naming the file.
    pub message: String,
}

/// The outcome of a build.
#[derive(Debug, Clone)]
pub struct BuildResult {
    /// Source files processed this build (not served from cache).
    pub processed: usize,
    /// Source files served from the cache.
    pub cached: usize,
    /// Generators executed rather than replayed from cache.
    pub generated: usize,
    /// Files dropped by processors.
    pub dropped: usize,
    /// Total wall-clock build duration.
    pub duration: Duration,
    /// The set of output paths written/removed.
    pub changes: ChangeReport,
    /// xxh3 over every pack output path and its content hash, in path order. It
    /// identifies the engine's logical output set, not the files on disk.
    pub output_digest: u64,
    /// The lint findings, errors first, then by path. They never fail the build itself.
    pub lint: Vec<LintFinding>,
}
