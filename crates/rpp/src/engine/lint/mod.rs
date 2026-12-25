//! Checks of the final pack output: the built-in rules and the plugins' rules.

mod builtin;
mod plugin;

use std::path::Path;

use crate::config::{Config, LintConfig, LintLevel};
use crate::error::{Error, Result};
use crate::model::PluginFactory;
use crate::util::glob::GlobSet;

use super::result::LintFinding;
use super::session::BuildSession;

pub(super) use self::plugin::validate_levels;

/// The findings of every enabled rule: errors first, then by path.
pub(super) fn check(session: &BuildSession<'_>) -> Result<Vec<LintFinding>> {
    let mut findings = Findings {
        ignored: GlobSet::new(&session.engine.config.lint.ignore).map_err(Error::Build)?,
        found: Vec::new(),
    };
    builtin::check(session, &mut findings)?;
    plugin::check(session, &mut findings)?;
    let mut found = findings.found;
    found.sort_by(|a, b| b.level.cmp(&a.level).then_with(|| a.path.cmp(&b.path)));
    Ok(found)
}

/// Collects findings, leaving out those of disabled rules and ignored files.
struct Findings {
    ignored: GlobSet,
    found: Vec<LintFinding>,
}

impl Findings {
    fn report(&mut self, rule: &str, level: LintLevel, path: &str, message: String) {
        if level != LintLevel::Off && !self.ignored.is_match(path) {
            self.found.push(LintFinding {
                rule: rule.to_owned(),
                level,
                path: path.to_owned(),
                message,
            });
        }
    }
}
