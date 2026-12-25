//! The incremental build manifest (spec §7).
//!
//! Persisted as bincode at `.rpp/cache/manifest.bin`. A corrupt or
//! version-mismatched manifest is treated as empty (triggering a full rebuild).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::util::versioned::{self, Versioned};

/// Current on-disk manifest format version. Bumping forces a full rebuild.
pub(crate) const MANIFEST_VERSION: u32 = 4;

/// A file fingerprint used for fast change detection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fingerprint {
    /// Modification time in nanoseconds since the Unix epoch.
    pub(crate) mtime_ns: u128,
    /// File size in bytes.
    pub(crate) size: u64,
    /// xxh3-64 content hash.
    pub(crate) xxh3: u64,
}

/// A single output produced for a source file or generator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OutputRef {
    /// Relative output path.
    pub(crate) path: String,
    /// CAS object key (xxh3-64 of the contents).
    pub(crate) object: u64,
}

/// Per-source-file cache entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileEntry {
    /// Source-file fingerprint.
    pub(crate) fingerprint: Fingerprint,
    /// Hash over the ordered processor chain that applied to this file.
    pub(crate) chain_key: u64,
    /// Output files (empty means the file was dropped).
    pub(crate) outputs: Vec<OutputRef>,
}

/// The kind of read a generator performed, used to record its dependency set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ReadKind {
    /// A `list_files(glob)` query.
    List,
    /// A `list_source_files(glob)` query.
    SourceList,
    /// A `read_file(path)` of a processed output.
    File,
    /// A `read_source(path)` of a raw source file.
    Source,
}

/// A single recorded generator dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReadRecord {
    /// What kind of read this was.
    pub(crate) kind: ReadKind,
    /// The query key (glob for List, path for File/Source).
    pub(crate) key: String,
    /// Hash of the read result, used to detect changes on replay.
    pub(crate) hash: u64,
}

/// Per-generator cache entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GeneratorEntry {
    /// The owning plugin's cache key.
    pub(crate) plugin_key: u64,
    /// The recorded read-set from the last run.
    pub(crate) read_set: Vec<ReadRecord>,
    /// Ordered output mutations produced by the generator.
    pub(crate) mutations: Vec<GeneratorMutation>,
    /// Overlays the generator emitted into, in first-emit order. Their files are `Emit`
    /// mutations under the overlay directory.
    pub(crate) overlays: Vec<OverlayRecord>,
}

/// A pack overlay a generator emitted into, with its format range clipped to the pack's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OverlayRecord {
    /// Overlay directory at the pack root.
    pub(crate) directory: String,
    /// Lowest format the overlay applies to.
    pub(crate) min: u32,
    /// Highest format the overlay applies to.
    pub(crate) max: u32,
}

/// One cached generator mutation, replayed in declaration order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum GeneratorMutation {
    /// Add or overwrite an output file.
    Emit(OutputRef),
    /// Add or overwrite an external generated artifact.
    EmitExternal {
        /// Named output root.
        root: String,
        /// Relative path inside the output root.
        path: String,
        /// CAS object key.
        object: u64,
    },
    /// Remove an output file.
    Remove(String),
}

/// The full build manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Manifest {
    /// Format version.
    pub(crate) version: u32,
    /// Global cache key (rpp version + config + plugin keys).
    pub(crate) global_key: u64,
    /// Per-source-file entries, keyed by relative source path.
    pub(crate) files: BTreeMap<String, FileEntry>,
    /// Per-generator entries, keyed by plugin id.
    pub(crate) generators: BTreeMap<String, GeneratorEntry>,
}

impl Manifest {
    /// Create an empty manifest for the given global key.
    pub(crate) fn empty(global_key: u64) -> Self {
        Self {
            version: MANIFEST_VERSION,
            global_key,
            files: BTreeMap::new(),
            generators: BTreeMap::new(),
        }
    }

    /// Load a manifest from disk, returning `None` if it is missing, corrupt, or
    /// a version mismatch (all of which mean "rebuild from scratch").
    pub(crate) fn load(path: &Path) -> Option<Self> {
        versioned::load(path).ok().flatten()
    }

    /// Persist the manifest to disk (creating parent directories).
    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        versioned::save(path, self)
    }

    /// Every CAS object referenced by file outputs or generator emits.
    pub(crate) fn live_objects(&self) -> HashSet<u64> {
        let files = self
            .files
            .values()
            .flat_map(|entry| entry.outputs.iter().map(|out| out.object));
        let generators = self
            .generators
            .values()
            .flat_map(|entry| &entry.mutations)
            .filter_map(|mutation| match mutation {
                GeneratorMutation::Emit(out) => Some(out.object),
                GeneratorMutation::EmitExternal { object, .. } => Some(*object),
                GeneratorMutation::Remove(_) => None,
            });
        files.chain(generators).collect()
    }
}

impl Versioned for Manifest {
    const VERSION: u32 = MANIFEST_VERSION;

    fn version(&self) -> u32 {
        self.version
    }
}
