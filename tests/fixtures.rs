//! Every fixture states its own expectation inline: `//~ RULE, RULE` on a line means exactly
//! those findings are reported on it. A finding with no annotation fails, and so does an
//! annotation with no finding, so a rule can neither over-report nor go quiet unnoticed.
//! A `NAME.fixed` beside a fixture is the file after `--fix --maybe` reaches its fixed point.
use hirsel_lint::rules::RULES;
use hirsel_lint::{Options, check};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

type Expectations = BTreeMap<(String, usize), Vec<String>>;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "hirsel") {
            out.push(path);
        }
    }
}

fn expected(root: &Path, files: &[PathBuf]) -> Expectations {
    let mut expected = Expectations::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for (i, line) in std::fs::read_to_string(file).unwrap().lines().enumerate() {
            if let Some((_, rules)) = line.split_once("//~") {
                let mut rules: Vec<String> =
                    rules.split(',').map(|r| r.trim().to_owned()).collect();
                rules.sort();
                expected.insert((rel.clone(), i + 1), rules);
            }
        }
    }
    expected
}

fn reported(paths: &[PathBuf], root: &Path, options: &Options) -> Expectations {
    let (project, report, _) = check(paths, options, None).unwrap();
    assert!(
        report.unparsed.is_empty(),
        "fixtures must parse: {:?}",
        report.unparsed
    );
    let mut reported = Expectations::new();
    for finding in &report.findings {
        // Workspace sites are relative to the workspace; file sites are the path given.
        let path = if project.workspace {
            root.join(&finding.primary.module)
        } else {
            PathBuf::from(&finding.primary.module)
        };
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        reported
            .entry((rel, finding.primary.line))
            .or_default()
            .push(finding.rule.to_owned());
    }
    reported.values_mut().for_each(|rules| rules.sort());
    reported
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hirsel-lint-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn lint_fixtures_report_exactly_their_annotations() {
    let root = fixtures().join("lints");
    let mut files = vec![];
    sources(&root, &mut files);
    assert!(!files.is_empty());
    for file in files {
        let one = [file.clone()];
        assert_eq!(
            reported(&one, &root, &Options::default()),
            expected(&root, &one),
            "{}",
            file.display()
        );
    }
}

#[test]
fn workspace_fixtures_report_exactly_their_annotations() {
    for (name, production) in [("app", false), ("production", true)] {
        let root = fixtures().join("workspaces").join(name);
        let mut files = vec![];
        sources(&root, &mut files);
        let options = Options {
            production,
            ..Options::default()
        };
        assert_eq!(
            reported(
                std::slice::from_ref(&root),
                &root.canonicalize().unwrap(),
                &options
            ),
            expected(&root, &files),
            "{name}"
        );
    }
}

#[test]
fn fixes_reach_the_golden_files_and_leave_nothing_fixable() {
    let root = fixtures().join("lints");
    let work = scratch("lints");
    copy(&root, &work);
    let mut files = vec![];
    sources(&work, &mut files);
    for file in files {
        let (_, report, applied) =
            check(std::slice::from_ref(&file), &Options::default(), Some(true)).unwrap();
        assert!(applied.refused.is_empty(), "a fix broke {}", file.display());
        assert!(
            report.unparsed.is_empty(),
            "{} no longer parses",
            file.display()
        );
        let left: Vec<_> = report
            .findings
            .iter()
            .filter(|f| !f.fixes.is_empty())
            .collect();
        assert!(
            left.is_empty(),
            "{}: fixable findings remain: {left:?}",
            file.display()
        );
        let golden = root.join(format!(
            "{}.fixed",
            file.file_name().unwrap().to_string_lossy()
        ));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            std::fs::read_to_string(&golden)
                .unwrap_or_else(|_| panic!("{} has no golden file", golden.display())),
            "{}",
            file.display()
        );
    }
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn deleting_dead_code_converges_and_keeps_everything_live() {
    let work = scratch("app");
    copy(&fixtures().join("workspaces/app"), &work);
    let options = Options {
        only: vec!["DEAD-1".to_owned()],
        ..Options::default()
    };
    let (project, report, applied) =
        check(std::slice::from_ref(&work), &options, Some(true)).unwrap();
    assert!(applied.refused.is_empty());
    assert_eq!(applied.fixes, 14);
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert!(report.unparsed.is_empty());
    let names: BTreeSet<&str> = project.defs.iter().map(|d| d.name.as_str()).collect();
    for live in [
        "main",
        "used",
        "reached",
        "kept_by_directive",
        "kept_helper",
        "templated",
        "named_in_manifest",
        "only_tested",
        "double",
        "stable_interface",
        "internal_used",
        "same_module_helper",
        "Shape",
        "LIVE_LIMIT",
        "now_ms",
    ] {
        assert!(names.contains(live), "`{live}` was deleted");
    }
    for dead in [
        "orphan",
        "cycle_a",
        "cycle_b",
        "recursive",
        "unused_pub",
        "only_from_dead",
        "Unused",
        "DEAD_LIMIT",
        "triple",
        "internal_dead",
        "never_called",
    ] {
        assert!(!names.contains(dead), "`{dead}` survived");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn every_rule_is_documented_and_exercised() {
    let mut exercised = BTreeSet::new();
    let mut files = vec![];
    sources(&fixtures(), &mut files);
    for rules in expected(&fixtures(), &files).into_values() {
        exercised.extend(rules);
    }
    for rule in RULES {
        let (prefix, number) = rule.id.split_once('-').expect("rule ids are PREFIX-number");
        assert!(
            prefix.chars().all(|c| c.is_ascii_uppercase()),
            "{}",
            rule.id
        );
        assert!(number.parse::<u32>().is_ok(), "{}", rule.id);
        for (part, text) in [
            ("what", rule.what),
            ("why", rule.why),
            ("bad", rule.bad),
            ("good", rule.good),
            ("limits", rule.limits),
        ] {
            assert!(!text.trim().is_empty(), "{} has no `{part}`", rule.id);
        }
        assert!(
            exercised.contains(rule.id),
            "{} has no fixture expecting it",
            rule.id
        );
    }
    let known: BTreeSet<&str> = RULES.iter().map(|r| r.id).collect();
    for id in &exercised {
        assert!(
            known.contains(id.as_str()),
            "fixtures expect unknown rule `{id}`"
        );
    }
}
