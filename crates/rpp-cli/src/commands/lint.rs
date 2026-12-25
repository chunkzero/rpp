//! `rpp lint`: check the built pack without writing it, and lint output shared with `build`.

use std::path::Path;

use anyhow::{bail, Result};
use rpp::config::LintLevel;
use rpp::engine::LintFinding;

use super::build::resolve_plugins;
use crate::project::Project;
use crate::{codegen, ui};

/// How many findings `build` and one `dev` rebuild list before summarizing the rest.
pub(super) const FINDINGS_SHOWN: usize = 20;

/// Run the lint command from `dir`.
pub fn run(dir: &Path) -> Result<()> {
    let project = Project::discover(dir)?;
    ui::intro("Lint resource pack");
    codegen::write_best_effort(&project.root);
    let engine = resolve_plugins(&project)?;
    ui::phase("Checking");
    let findings = engine.lint()?;
    report(&findings, usize::MAX);
    fail_on_errors(&findings)?;
    ui::success(match findings.len() {
        0 => "No problems found".to_owned(),
        warnings => count(warnings, "warning"),
    });
    Ok(())
}

/// Show the first `shown` findings and count the rest.
pub(super) fn report(findings: &[LintFinding], shown: usize) {
    for finding in findings.iter().take(shown) {
        let line = line(finding);
        if finding.level == LintLevel::Error {
            ui::problem(line);
        } else {
            ui::warn(line);
        }
    }
    if findings.len() > shown {
        ui::warn(hidden(findings.len() - shown));
    }
}

pub(super) fn line(finding: &LintFinding) -> String {
    format!("{} ({})", finding.message, finding.rule.name())
}

/// The summary of `count` findings that are not shown.
pub(super) fn hidden(count: usize) -> String {
    format!("{count} more; run `rpp lint` to see all of them")
}

/// Fail when any finding is an error.
pub(super) fn fail_on_errors(findings: &[LintFinding]) -> Result<()> {
    let errors = findings
        .iter()
        .filter(|finding| finding.level == LintLevel::Error)
        .count();
    if errors > 0 {
        bail!("{}", count(errors, "lint error"));
    }
    Ok(())
}

fn count(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}
