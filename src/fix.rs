//! Applying fixes. Every fix is a patch against the same baseline; a fix that overlaps one
//! already taken waits for the next round, and a file whose result no longer parses is left
//! untouched and reported, because that is a bug in a rule.
use crate::diag::{Edit, Finding};
use crate::project::Project;
use crate::rules::Applicability;
use hirsel_core_syntax::{ParseMode, Symbols, parse};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Applied {
    pub fixes: usize,
    /// Files a fix would have broken; nothing was written to them.
    pub refused: Vec<String>,
}

pub fn apply(project: &Project, findings: &[Finding], maybe: bool) -> Result<Applied, String> {
    let mut per_file: BTreeMap<usize, Vec<&Vec<Edit>>> = BTreeMap::new();
    for fix in findings.iter().flat_map(|f| f.fixes.first()) {
        if fix.applicability == Applicability::Maybe && !maybe {
            continue;
        }
        let Some(first) = fix.edits.first() else {
            continue;
        };
        if fix.edits.iter().all(|e| e.file == first.file) {
            per_file.entry(first.file).or_default().push(&fix.edits);
        }
    }
    let mut applied = Applied::default();
    for (index, mut fixes) in per_file {
        let file = &project.files[index];
        fixes.sort_by_key(|edits| edits.iter().map(|e| e.span.start).min());
        let mut taken: Vec<&Edit> = vec![];
        let mut count = 0;
        for edits in fixes {
            let clear = edits.iter().all(|e| {
                file.text().get(e.span.start as usize..e.span.end as usize) == Some(e.old.as_str())
                    && taken
                        .iter()
                        .all(|t| e.span.end <= t.span.start || e.span.start >= t.span.end)
            });
            if clear {
                taken.extend(edits.iter());
                count += 1;
            }
        }
        taken.sort_by_key(|e| std::cmp::Reverse(e.span.start));
        let mut text = file.text().to_owned();
        for e in taken {
            text.replace_range(e.span.start as usize..e.span.end as usize, &e.text);
        }
        let out = parse(&text, ParseMode::Source, &mut Symbols::default());
        if !out.diagnostics.is_empty() || out.syntax.items.iter().any(|i| i.has_errors) {
            applied.refused.push(file.rel.clone());
            continue;
        }
        std::fs::write(&file.path, text).map_err(|e| format!("{}: {e}", file.path.display()))?;
        applied.fixes += count;
    }
    Ok(applied)
}
