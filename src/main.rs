use hirsel_lint::project::Project;
use hirsel_lint::rules::{RULES, explain, rule};
use hirsel_lint::{Options, dead};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
hirsel-lint: dead code analysis and idiom lints for Hirsel

  hirsel-lint check [DIR | FILE.hirsel ...] [--json] [--fix [--maybe]] [--production]
                    [--only RULE,..] [--skip RULE,..]
  hirsel-lint why NAME | MODULE.NAME [DIR]     the chain of uses that keeps a definition live
  hirsel-lint explain RULE                     what a rule reports, why, and what to write
  hirsel-lint rules [--json]                   the catalogue

DIR is a workspace or package directory holding hirsel.hcfg (default: the current directory).
Named files are linted without a manifest, so the DEAD rules do not run on them.

Exit status: 0 no findings, 1 findings, 2 the request could not be carried out.";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("hirsel-lint: {message}");
            ExitCode::from(2)
        }
    }
}

fn list(value: Option<&String>) -> Result<Vec<String>, String> {
    let ids: Vec<String> = value
        .ok_or("a rule list is missing")?
        .split(',')
        .map(str::to_owned)
        .collect();
    match ids.iter().find(|id| rule(id).is_none()) {
        Some(unknown) => Err(format!(
            "`{unknown}` is not a rule; see `hirsel-lint rules`"
        )),
        None => Ok(ids),
    }
}

fn run(args: Vec<String>) -> Result<u8, String> {
    let Some(command) = args.first() else {
        println!("{USAGE}");
        return Ok(2);
    };
    let rest = &args[1..];
    match command.as_str() {
        "check" => check(rest),
        "why" => {
            let query = rest.first().ok_or("`why` needs a definition name")?;
            let dir = rest
                .get(1)
                .map_or_else(|| PathBuf::from("."), PathBuf::from);
            let project = Project::load(&[dir])?;
            for line in dead::why(&project, query) {
                println!("{line}");
            }
            Ok(0)
        }
        "explain" => {
            let id = rest.first().ok_or("`explain` needs a rule id")?;
            let rule = rule(id).ok_or_else(|| format!("`{id}` is not a rule"))?;
            print!("{}", explain(rule));
            Ok(0)
        }
        "rules" => {
            if rest.iter().any(|a| a == "--json") {
                let rows: Vec<_> = RULES
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id, "title": r.title, "default": r.default, "fix": r.fix,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows).unwrap());
            } else {
                for r in RULES {
                    let state = if r.default { "on " } else { "off" };
                    println!("{:7} {state}  {}", r.id, r.title);
                }
            }
            Ok(0)
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(0)
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

fn check(args: &[String]) -> Result<u8, String> {
    let mut options = Options::default();
    let (mut json, mut fixing, mut maybe) = (false, false, false);
    let mut paths = vec![];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--fix" => fixing = true,
            "--maybe" => maybe = true,
            "--production" => options.production = true,
            "--only" => options.only = list(args.next())?,
            "--skip" => options.skip = list(args.next())?,
            flag if flag.starts_with('-') => return Err(format!("unknown flag `{flag}`")),
            path => paths.push(PathBuf::from(path)),
        }
    }
    if maybe && !fixing {
        return Err("`--maybe` widens `--fix`; pass both".into());
    }
    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }
    let (_, report, fixed) = hirsel_lint::check(&paths, &options, fixing.then_some(maybe))?;
    if json {
        let mut document = serde_json::to_value(&report).unwrap();
        if fixing {
            document["fixed"] = serde_json::json!({
                "fixes": fixed.fixes, "refused": fixed.refused,
            });
        }
        println!("{}", serde_json::to_string_pretty(&document).unwrap());
    } else {
        for finding in &report.findings {
            println!("{}", finding.render());
        }
        for file in &report.unparsed {
            eprintln!(
                "{file} (does not parse; nothing is reported in this file, run `hirsel check`)"
            );
        }
        if fixing {
            eprintln!("applied {} fixes", fixed.fixes);
        }
        let counts: Vec<String> = report
            .counts
            .iter()
            .map(|(rule, n)| format!("{rule} {n}"))
            .collect();
        eprintln!(
            "{} files, {} definitions, {} findings{}{}",
            report.files,
            report.definitions,
            report.findings.len(),
            if counts.is_empty() { "" } else { ": " },
            counts.join(", ")
        );
    }
    if !fixed.refused.is_empty() {
        return Err(format!(
            "a fix would have left these files unparseable, so they were not written: {}. This is a bug in hirsel-lint.",
            fixed.refused.join(", ")
        ));
    }
    Ok(if report.findings.is_empty() { 0 } else { 1 })
}
