//! `// hirsel-lint: allow RULE -- reason`. A directive on a line of its own covers the next
//! line that holds code; one after code covers its own line. The reason is required, and a
//! directive that suppresses nothing is itself reported.
use crate::diag::{Finding, edit};
use crate::project::Project;
use crate::rules::{Applicability, rule};
use hirsel_core_syntax::TokenKind;
use std::collections::HashSet;

pub struct Directive {
    pub file: usize,
    pub rule: &'static str,
    /// The line whose findings it covers.
    pub target: usize,
    span: (u32, u32),
    pub used: bool,
}

const MARK: &str = "hirsel-lint:";

pub fn collect(project: &Project, findings: &mut Vec<Finding>) -> Vec<Directive> {
    let mut directives = vec![];
    for (index, file) in project.files.iter().enumerate() {
        if !file.parse_ok || project.packages[file.package].is_vendored() {
            continue;
        }
        let tokens = file.tokens();
        for (at, token) in tokens.iter().enumerate() {
            if token.kind != TokenKind::LineComment {
                continue;
            }
            let text = &file.text()[token.span.start as usize..token.span.end as usize];
            let Some(body) = text.trim_start_matches('/').trim().strip_prefix(MARK) else {
                continue;
            };
            let line = file.line(token.span.start);
            let malformed = |why: &str| {
                Finding::new(
                    "SUP-1",
                    index,
                    file,
                    token.span.start,
                    token.span.end,
                    format!("lint directive {why}"),
                    "write `// hirsel-lint: allow RULE -- reason`",
                )
            };
            let Some(rest) = body.trim().strip_prefix("allow ") else {
                findings.push(malformed("is not an `allow`"));
                continue;
            };
            let id = rest.split_whitespace().next().unwrap_or("");
            let reason = rest[id.len()..]
                .trim()
                .strip_prefix("--")
                .map_or("", str::trim);
            let Some(known) = rule(id).filter(|r| !r.id.starts_with("SUP-")) else {
                findings.push(malformed(&format!(
                    "names `{id}`, which is not a rule it can allow"
                )));
                continue;
            };
            if reason.is_empty() {
                findings.push(malformed("gives no reason"));
                continue;
            }
            let code_before = tokens[..at]
                .iter()
                .rev()
                .take_while(|t| file.line(t.span.start) == line)
                .any(|t| !t.kind.is_trivia());
            let target = if code_before {
                line
            } else {
                tokens[at + 1..]
                    .iter()
                    .find(|t| !t.kind.is_trivia() && t.kind != TokenKind::Eof)
                    .map_or(line, |t| file.line(t.span.start))
            };
            directives.push(Directive {
                file: index,
                rule: known.id,
                target,
                span: (token.span.start, token.span.end),
                used: false,
            });
        }
    }
    directives
}

/// Definitions an `allow DEAD-1` directive covers: those named on its target line.
pub fn allowed_defs(project: &Project, directives: &[Directive]) -> HashSet<usize> {
    project
        .defs
        .iter()
        .enumerate()
        .filter(|(_, def)| {
            let line = project.files[def.file].line(def.name_span.0);
            directives
                .iter()
                .any(|d| d.rule == "DEAD-1" && d.file == def.file && d.target == line)
        })
        .map(|(d, _)| d)
        .collect()
}

/// Drop the findings directives cover, then report the directives that covered nothing.
pub fn apply(
    project: &Project,
    mut directives: Vec<Directive>,
    kept: &HashSet<usize>,
    ran: &dyn Fn(&str) -> bool,
    findings: &mut Vec<Finding>,
) {
    for d in kept {
        let def = &project.defs[*d];
        let line = project.files[def.file].line(def.name_span.0);
        for directive in &mut directives {
            if directive.rule == "DEAD-1" && directive.file == def.file && directive.target == line
            {
                directive.used = true;
            }
        }
    }
    findings.retain(|finding| {
        let mut covered = false;
        for directive in &mut directives {
            if directive.rule == finding.rule
                && directive.file == finding.file
                && directive.target == finding.primary.line
            {
                directive.used = true;
                covered = true;
            }
        }
        !covered
    });
    for directive in directives.iter().filter(|d| !d.used && ran(d.rule)) {
        let file = &project.files[directive.file];
        let (start, end) = directive.span;
        // A directive alone on its line goes with the line; one after code goes alone.
        let line = file.line(start);
        let line_start = file.line_start(line);
        let alone = file.text()[line_start as usize..start as usize]
            .trim()
            .is_empty();
        let (from, to) = if alone {
            (line_start, file.line_start(line + 1))
        } else {
            (file.text()[..start as usize].trim_end().len() as u32, end)
        };
        findings.push(
            Finding::new(
                "SUP-2",
                directive.file,
                file,
                start,
                end,
                format!("`allow {}` suppresses nothing here", directive.rule),
                "delete the directive",
            )
            .with_fix(
                Applicability::Safe,
                vec![edit(directive.file, file, from, to, "")],
            ),
        );
    }
}
