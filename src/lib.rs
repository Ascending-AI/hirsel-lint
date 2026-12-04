//! Dead code analysis and idiom lints for Hirsel workspaces.
pub mod dead;
pub mod diag;
pub mod fix;
pub mod lints;
pub mod manifest;
pub mod output;
pub mod project;
pub mod rules;
pub mod source;
pub mod suppress;

use diag::{Finding, Site, Span};
use project::Project;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Default)]
pub struct Options {
    /// Also report what only tests reach (DEAD-2).
    pub production: bool,
    pub only: Vec<String>,
    pub skip: Vec<String>,
}

impl Options {
    pub fn runs(&self, id: &str) -> bool {
        if self.skip.iter().any(|s| s == id) {
            return false;
        }
        if !self.only.is_empty() {
            return self.only.iter().any(|s| s == id);
        }
        rules::rule(id).is_some_and(|r| r.default) || (id == "DEAD-2" && self.production)
    }
}

#[derive(serde::Serialize)]
pub struct Report {
    pub version: u32,
    pub root: String,
    pub files: usize,
    pub definitions: usize,
    /// Files the parser refused. Nothing is reported inside them; run `hirsel check`.
    pub unparsed: Vec<String>,
    pub counts: BTreeMap<&'static str, usize>,
    pub findings: Vec<Finding>,
}

/// Rounds of fix, re-read, re-analyse before giving up on reaching a fixed point.
const FIX_ROUNDS: usize = 8;

/// Load and analyse `paths`. With `fix`, apply fixes (`Some(true)` admits `maybe` ones) and
/// repeat until a round changes nothing; the report describes what is left.
pub fn check(
    paths: &[std::path::PathBuf],
    options: &Options,
    fix: Option<bool>,
) -> Result<(Project, Report, fix::Applied), String> {
    let mut applied = fix::Applied::default();
    let mut project = Project::load(paths)?;
    let mut report = analyze(&project, options);
    if let Some(maybe) = fix {
        for _ in 0..FIX_ROUNDS {
            let round = fix::apply(&project, &report.findings, maybe)?;
            applied.fixes += round.fixes;
            applied.refused.extend(round.refused);
            project = Project::load(paths)?;
            report = analyze(&project, options);
            if round.fixes == 0 {
                break;
            }
        }
    }
    Ok((project, report, applied))
}

pub fn analyze(project: &Project, options: &Options) -> Report {
    let mut findings = vec![];
    let directives = suppress::collect(project, &mut findings);
    lints::run(project, &mut findings);
    let mut kept = HashSet::new();
    if project.workspace {
        let allowed = suppress::allowed_defs(project, &directives);
        let dead = dead::analyze(
            project,
            options.production || options.runs("DEAD-2"),
            &allowed,
        );
        kept = dead.kept;
        findings.extend(dead.findings);
        for unlisted in &project.unlisted {
            findings.push(Finding {
                kind: "lint",
                rule: "DEAD-3",
                message: "source file is listed in no manifest, so the compiler never reads it"
                    .to_owned(),
                help: "add it to `sources` in its package's hirsel.hcfg, or delete it".to_owned(),
                primary: Site {
                    module: unlisted.clone(),
                    span: Span { start: 0, end: 0 },
                    line: 1,
                    column: 1,
                    line_text: String::new(),
                },
                causal: vec![],
                fixes: vec![],
                explain: "hirsel-lint explain DEAD-3".to_owned(),
                file: usize::MAX,
            });
        }
    }
    findings.retain(|f| options.runs(f.rule));
    if let Some(focus) = &project.focus {
        findings.retain(|f| f.primary.module.starts_with(focus.as_str()));
    }
    suppress::apply(
        project,
        directives,
        &kept,
        &|id| options.runs(id),
        &mut findings,
    );
    findings.retain(|f| options.runs(f.rule));
    findings.sort_by(|a, b| {
        (&a.primary.module, a.primary.span.start, a.rule).cmp(&(
            &b.primary.module,
            b.primary.span.start,
            b.rule,
        ))
    });
    let mut counts = BTreeMap::new();
    for finding in &findings {
        *counts.entry(finding.rule).or_default() += 1;
    }
    Report {
        version: 1,
        root: project.root.to_string_lossy().into_owned(),
        files: project.files.len(),
        definitions: project.defs.len(),
        unparsed: project
            .files
            .iter()
            .filter(|f| !f.parse_ok)
            .map(|f| match &f.refusal {
                Some(refusal) => format!("{}:{refusal}", f.rel),
                None => f.rel.clone(),
            })
            .collect(),
        counts,
        findings,
    }
}
