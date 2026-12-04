//! The rule catalogue. Each rule is declared once here; `explain`, `rules`, the README table
//! and the fixture tests all read this table, so a rule cannot exist without its doctrine.

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Applicability {
    /// Behaviour is preserved and the result still checks.
    Safe,
    /// Correct by this linter's evidence, but it changes memory, cost or a `pub` interface,
    /// or it rests on name matching the type checker has not confirmed.
    Maybe,
}

pub struct Rule {
    pub id: &'static str,
    pub title: &'static str,
    /// Off unless selected by `--production` or `--only`.
    pub default: bool,
    /// The strongest fix the rule may offer; an emitted fix above it is a bug.
    pub fix: Option<Applicability>,
    pub what: &'static str,
    pub why: &'static str,
    pub bad: &'static str,
    pub good: &'static str,
    /// What the rule deliberately does not report.
    pub limits: &'static str,
}

pub const RULES: &[Rule] = &[
    Rule {
        id: "DEAD-1",
        title: "unreachable definition",
        default: true,
        fix: Some(Applicability::Maybe),
        what: "A function, constant or type that no root of the workspace reaches. Roots are each \
               package's entry function, every `@test` function, the `pub` items of packages with \
               a registry name, items a manifest string names, and items carrying an `allow \
               DEAD-1` directive. Reachability is computed per item over the whole workspace, so \
               definitions that only reference each other are all reported in one run.",
        why: "The compiler checks unreached definitions and says nothing, so they accumulate: every \
              later reader and every agent pays to read, keep compiling and keep consistent code \
              that cannot run.",
        bad: "fn legacy_total(xs: List[u64]) -> u64 { 0 }   // nothing calls it",
        good: "// deleted",
        limits: "References are matched by name (`module.name`, or a bare name inside the module), \
                 never by type, so a name collision keeps a definition alive: the rule misses \
                 reports and does not invent them. Fields and variants are not reported. Nothing \
                 is reported inside `vendor/` or in a file the parser refuses.",
    },
    Rule {
        id: "DEAD-2",
        title: "definition reached only from tests",
        default: false,
        fix: None,
        what: "A definition outside the test sources that is reached from `@test` functions and \
               from no other root. Selected by `--production`.",
        why: "A test keeps its subject alive. When the product stopped using something, the test \
              and its subject can usually both go, and only this view shows it.",
        bad: "fn old_parse(s: String) -> u64 { 0 }   // called by tests.hirsel only",
        good: "// delete it with its tests, or allow it with the reason it is kept",
        limits: "No fix: whether the tests or the definition should stay is the author's call.",
    },
    Rule {
        id: "DEAD-3",
        title: "source file outside every manifest",
        default: true,
        fix: None,
        what: "A `.hirsel` file under a package directory that no `sources` or `tests.sources` \
               row lists.",
        why: "The compiler never reads it, so it is neither checked nor built and rots unseen.",
        bad: "packages/hub/old_routes.hirsel   // not in hirsel.hcfg",
        good: "// listed in `sources`, or deleted",
        limits: "Files under `vendor/`, and directories that hold their own `hirsel.hcfg`, are \
                 left to their own package.",
    },
    Rule {
        id: "LIT-1",
        title: "redundant numeric type suffix",
        default: true,
        fix: Some(Applicability::Safe),
        what: "A suffixed literal (`0u64`, `503u16`) where an expected type already fixes its \
               type: the initializer of a `let` or `const` written with that type, a `return` or \
               body tail under that declared result type, the right side of an assignment, the \
               right operand of an operator whose left operand has a type, the left operand when \
               the right is a plain place, an index, and an argument whose parameter type is that \
               type in every workspace function the callee can name.",
        why: "An unsuffixed literal takes its type from the expected type (LANG-3, LANG-11), and \
              one with no expected type is refused, so here the suffix restates what the compiler \
              already knows. It adds noise to every comparison and must be edited again whenever \
              the declared type changes.",
        bad: "let mut count: u64 = 0u64\nif list.len(xs) > 0u64 { count = count + 1u64 }",
        good: "let mut count: u64 = 0\nif list.len(xs) > 0 { count = count + 1 }",
        limits: "Keeps the suffix wherever it is the only source of the type: an untyped `let`, an \
                 interpolation field, two literal operands, a generic parameter. Not reported, \
                 though often redundant: constructor fields, calls into core and std, branches \
                 joined without an outer expected type, shift counts, and `1f64`, which without \
                 its suffix is an integer.",
    },
    Rule {
        id: "STR-1",
        title: "`string.from` of a literal",
        default: true,
        fix: Some(Applicability::Maybe),
        what: "`string.from(\"..\")` called on a string literal.",
        why: "A string literal already has type `String`: it is static, allocates nothing and is \
              never charged, and the first push grows it into new storage (core.md). Copying it \
              with `string.from` allocates and charges for an identical value.",
        bad: "state.json_err(403, string.from(\"forbidden\"))",
        good: "state.json_err(403, \"forbidden\")",
        limits: "The fix is `maybe`: it preserves the value but removes an allocation and its \
                 charge, which a budget test may observe.",
    },
    Rule {
        id: "LIST-1",
        title: "list built by pushing onto `list.new()`",
        default: true,
        fix: Some(Applicability::Maybe),
        what: "`let mut xs: List[T] = list.new()` followed directly by one or more \
               `list.push(mut xs, e)` statements whose values do not mention `xs`.",
        why: "Where the expected type is `List[T]`, `[a, b, c]` builds the list (SEM-9): it \
              reserves once for all its elements, evaluates them left to right and moves each \
              in. The pushes say the same thing one statement at a time, grow the storage as \
              they go, and hide the list's contents from a reader of the declaration.",
        bad: "let mut names: List[String] = list.new()\nlist.push(mut names, \"ada\")\nlist.push(mut names, \"grace\")",
        good: "let mut names: List[String] = [\"ada\", \"grace\"]",
        limits: "Only a `let mut` declared as `List[..]` or `Bytes`, and only the pushes before \
                 the first other statement; pushes in a loop or under a condition are not a \
                 literal. `mut` is kept, because later code may still change the list. The fix \
                 is `maybe`: the values are the same, but the list is reserved once at its exact \
                 size, which changes its capacity and charge. No fix is offered when a comment \
                 sits among the pushes.",
    },
    Rule {
        id: "OP-1",
        title: "assignment that restates its place",
        default: true,
        fix: Some(Applicability::Safe),
        what: "`q = q op e` where both `q` are the same plain place and `op` has a compound form.",
        why: "`q op= e` types as `q op e` (LANG-11) and names the place once, so the reader does \
              not have to compare two spellings to see that it is an update.",
        bad: "size_bytes = size_bytes + 1",
        good: "size_bytes += 1",
        limits: "Only a place written as a path; an indexed place is left alone because its index \
                 would be evaluated once instead of twice.",
    },
    Rule {
        id: "SUP-1",
        title: "malformed lint directive",
        default: true,
        fix: None,
        what: "A `// hirsel-lint:` comment that is not `allow RULE -- reason`, names an unknown \
               rule, or gives no reason.",
        why: "A suppression without a reason cannot be reviewed, and one that does not parse \
              silently suppresses nothing.",
        bad: "// hirsel-lint: allow DEAD-1",
        good: "// hirsel-lint: allow DEAD-1 -- called by the deploy script through `hirsel run`",
        limits: "Cannot itself be suppressed.",
    },
    Rule {
        id: "SUP-2",
        title: "lint directive that suppresses nothing",
        default: true,
        fix: Some(Applicability::Safe),
        what: "An `allow` directive whose rule reported nothing on the line it covers.",
        why: "A stale suppression hides the next real finding at that site and misleads readers \
              about the code beneath it.",
        bad: "// hirsel-lint: allow LIT-1 -- generic parameter\nlet n: u64 = 0",
        good: "let n: u64 = 0",
        limits: "An `allow DEAD-1` is used when it is the only thing keeping its item alive. \
                 Directives for a rule that did not run are not judged.",
    },
];

pub fn rule(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}

pub fn explain(rule: &Rule) -> String {
    let fix = match rule.fix {
        Some(Applicability::Safe) => "safe (applied by --fix)",
        Some(Applicability::Maybe) => "maybe (applied by --fix --maybe)",
        None => "none",
    };
    format!(
        "{}: {}\n\nWhat it reports\n  {}\n\nWhy\n  {}\n\nInstead of\n{}\n\nWrite\n{}\n\nNot reported\n  {}\n\nFix: {fix}\nDefault: {}\n",
        rule.id,
        rule.title,
        rule.what,
        rule.why,
        indent(rule.bad),
        indent(rule.good),
        rule.limits,
        if rule.default { "on" } else { "off" },
    )
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
