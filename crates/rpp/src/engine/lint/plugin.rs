//! Rules declared by plugins, run on the worker pool and cached per file.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::RuleReport;
use crate::util::hash::HashWriter;
use crate::util::versioned::{self, Versioned};

use super::super::output::OutputContent;
use super::super::worker::{CheckJob, RuleRef, Task, TaskResult};
use super::*;

/// Fail when `config` sets the level of a plugin rule that no plugin declares.
pub(in crate::engine) fn validate_levels(
    config: &Config,
    factories: &[Arc<dyn PluginFactory>],
    config_path: &Path,
) -> Result<()> {
    for id in config.lint.rules.keys() {
        let Some((plugin, rule)) = id.split_once('/') else {
            continue;
        };
        let message = match factories.iter().find(|factory| factory.id() == plugin) {
            None => format!("`lint.rules` sets `{id}`, but the project has no plugin `{plugin}`"),
            Some(factory) if factory.rules().iter().any(|def| def.name == rule) => continue,
            Some(factory) => {
                let names: Vec<_> = factory
                    .rules()
                    .iter()
                    .map(|def| format!("`{plugin}/{}`", def.name))
                    .collect();
                let known = if names.is_empty() {
                    "it has no rules".to_owned()
                } else {
                    format!("its rules are {}", names.join(", "))
                };
                format!("`lint.rules` sets `{id}`, but plugin `{plugin}` has no such rule; {known}")
            }
        };
        return Err(Error::Config {
            path: config_path.to_path_buf(),
            message,
        });
    }
    Ok(())
}

/// The messages of every cacheable rule in the last build, by [`Rule::file_key`].
#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    messages: BTreeMap<u64, Vec<String>>,
}

impl Versioned for Cache {
    const VERSION: u32 = 1;

    fn version(&self) -> u32 {
        self.version
    }
}

/// An enabled rule.
struct Rule {
    /// `<plugin>/<name>`.
    id: String,
    target: RuleRef,
    level: LintLevel,
    globs: GlobSet,
    /// Identifies the rule's code, options and pack config, when its results may be cached.
    key: Option<u64>,
}

impl Rule {
    /// Whether the rule checks `path`. Globs also match below an overlay directory.
    fn matches(&self, path: &str) -> bool {
        let in_overlay = path
            .split_once('/')
            .map(|(_, rest)| rest)
            .filter(|rest| rest.starts_with("assets/"));
        self.globs.is_match(path) || in_overlay.is_some_and(|rest| self.globs.is_match(rest))
    }

    fn file_key(&self, path: &str, content: &OutputContent) -> Option<u64> {
        let mut writer = HashWriter::new();
        writer.write_u64(self.key?);
        writer.write_str(path);
        writer.write_u64(content.key());
        Some(writer.finish())
    }
}

fn enabled_rules(session: &BuildSession<'_>) -> Result<Vec<Rule>> {
    let engine = session.engine;
    let mut rules = Vec::new();
    for (plugin_index, factory) in engine.factories.iter().enumerate() {
        for def in factory.rules() {
            let id = format!("{}/{}", factory.id(), def.name);
            let level = *engine.config.lint.rules.get(&id).unwrap_or(&def.level);
            if level == LintLevel::Off {
                continue;
            }
            let key = factory.cacheable_processors().then(|| {
                let mut writer = HashWriter::new();
                writer.write_u64(session.manifest.global_key);
                writer.write_u64(factory.processor_key());
                writer.write_str(&def.name);
                writer.finish()
            });
            rules.push(Rule {
                globs: GlobSet::new(&def.patterns)
                    .map_err(|e| Error::Build(format!("lint rule `{id}`: {e}")))?,
                target: RuleRef {
                    plugin_index,
                    name: def.name.clone(),
                },
                id,
                level,
                key,
            });
        }
    }
    Ok(rules)
}

/// Report what the enabled plugin rules find in the output of `session`.
pub(super) fn check(session: &BuildSession<'_>, findings: &mut Findings) -> Result<()> {
    let rules = enabled_rules(session)?;
    if rules.is_empty() {
        return Ok(());
    }
    let cache_path = session.engine.cache_dir.join("lint-rules.bin");
    let previous = match versioned::load::<Cache>(&cache_path) {
        Ok(Some(cache)) => cache.messages,
        _ => BTreeMap::new(),
    };

    // Reports by path and index in `rules`, so their order does not depend on the workers.
    let mut reports: BTreeMap<(&str, usize), RuleReport> = BTreeMap::new();
    let mut jobs = Vec::new();
    for (path, content) in session.output.files() {
        if findings.ignored.is_match(path) {
            continue;
        }
        let mut uncached = Vec::new();
        for (index, rule) in rules.iter().enumerate().filter(|(_, r)| r.matches(path)) {
            let key = rule.file_key(path, content);
            match key.and_then(|key| previous.get(&key)) {
                Some(messages) => {
                    let report = RuleReport {
                        messages: messages.clone(),
                        failure: None,
                    };
                    reports.insert((path, index), report);
                }
                None => uncached.push(index),
            }
        }
        if !uncached.is_empty() {
            jobs.push((path.as_str(), content, uncached));
        }
    }
    run(session, &rules, &jobs, &mut reports)?;

    let mut messages = BTreeMap::new();
    for ((path, index), report) in reports {
        let rule = &rules[index];
        for message in &report.messages {
            findings.report(&rule.id, rule.level, path, format!("`{path}`: {message}"));
        }
        match report.failure {
            Some(failure) => {
                let message = format!("`{path}`: the rule failed: {failure}");
                findings.report(&rule.id, rule.level, path, message);
            }
            None => {
                let content = &session.output.files()[path];
                if let Some(key) = rule.file_key(path, content) {
                    messages.insert(key, report.messages);
                }
            }
        }
    }
    let version = Cache::VERSION;
    versioned::save(&cache_path, &Cache { version, messages })
}

/// Run `jobs`, each a file with the indices of the rules to run on it, on the worker pool.
fn run<'a>(
    session: &BuildSession<'_>,
    rules: &[Rule],
    jobs: &[(&'a str, &OutputContent, Vec<usize>)],
    reports: &mut BTreeMap<(&'a str, usize), RuleReport>,
) -> Result<()> {
    if jobs.is_empty() {
        return Ok(());
    }
    let engine = session.engine;
    let mut slot = engine.pool.lock();
    let pool = engine.take_pool(&mut slot, &session.store);
    let mut receive = || {
        let Some(TaskResult::Check(result)) = pool.recv() else {
            return Err(Error::Build("worker pool closed early".into()));
        };
        let (path, _, indices) = &jobs[result.job];
        for (index, report) in indices.iter().zip(result.reports?) {
            reports.insert((path, *index), report);
        }
        Ok(())
    };
    // At most one job per worker is outstanding, which bounds the contents held in memory.
    let limit = engine.worker_count();
    for (job, (path, content, indices)) in jobs.iter().enumerate() {
        if job >= limit {
            receive()?;
        }
        pool.submit(Task::Check(CheckJob {
            job,
            path: (*path).to_owned(),
            content: (*content).clone(),
            rules: indices
                .iter()
                .map(|index| rules[*index].target.clone())
                .collect(),
        }))?;
    }
    for _ in 0..jobs.len().min(limit) {
        receive()?;
    }
    *slot = Some(pool);
    Ok(())
}
