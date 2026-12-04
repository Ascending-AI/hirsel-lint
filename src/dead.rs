//! Whole-workspace reachability. The rules for what uses what:
//!
//! (1) Roots
//!   (1.1) the entry function a package's manifest names (`main.main` by default);
//!   (1.2) every `@test` function, unless `--production`;
//!   (1.3) every `pub` item of a package whose name is not `local/..`: its external interface;
//!   (1.4) every item a string of its package's manifest names;
//!   (1.5) every item that is not a function, constant or type (`drop`, `clone` hooks), and
//!         every item of a file the parser refused;
//!   (1.6) every item an `allow DEAD-1` directive covers.
//! (2) Uses, from an item to a definition
//!   (2.1) a bare name uses each definition of that name in the item's own module;
//!   (2.2) `head.name` uses each definition `name` in a module called `head`, and each in a
//!         package `head` names by alias or by the last component of its name;
//!   (2.3) `head.name` spelled inside a string literal uses what (2.2) says: a template that
//!         writes Hirsel source reaches what it names;
//!   (2.4) an item never uses itself, so recursion alone keeps nothing alive.
//! (3) A definition is live when a root reaches it through uses. Uses are over-approximated
//!     (names, not types), so the dead set is under-approximated: it can miss, not invent.
use crate::diag::{Causal, Finding, edit, site};
use crate::project::{Def, Project};
use crate::rules::Applicability;
use hirsel_core_syntax::TokenKind;
use std::collections::{BTreeSet, HashSet, VecDeque};

pub struct Graph {
    /// First node of each file; a node is one item.
    base: Vec<usize>,
    /// Node of each definition.
    def_node: Vec<usize>,
    /// Definition of each node, if it is one.
    node_def: Vec<Option<usize>>,
    uses: Vec<Vec<usize>>,
    used_by: Vec<Vec<usize>>,
}

impl Graph {
    pub fn build(project: &Project) -> Self {
        let mut base = vec![];
        let mut nodes = 0;
        for file in &project.files {
            base.push(nodes);
            nodes += file.syntax.items.len();
        }
        let mut node_def = vec![None; nodes];
        let def_node: Vec<usize> = project
            .defs
            .iter()
            .enumerate()
            .map(|(d, def)| {
                let node = base[def.file] + def.item;
                node_def[node] = Some(d);
                node
            })
            .collect();
        let mut uses = vec![vec![]; nodes];
        let mut used_by = vec![vec![]; nodes];
        for (f, file) in project.files.iter().enumerate() {
            for (i, item) in file.syntax.items.iter().enumerate() {
                let node = base[f] + i;
                let significant: Vec<u32> = item
                    .tokens
                    .clone()
                    .filter(|t| !file.token(*t).kind.is_trivia())
                    .collect();
                let mut targets = BTreeSet::new();
                for (at, t) in significant.iter().enumerate() {
                    if is_text(file.token(*t).kind) {
                        for (head, name) in dotted(file.token_text(*t)) {
                            targets.extend(project.qualified(head, name));
                        }
                    }
                    if file.token(*t).kind != TokenKind::Ident {
                        continue;
                    }
                    let name = file.token_text(*t);
                    let head = (at >= 2
                        && file.token(significant[at - 1]).kind == TokenKind::Dot
                        && file.token(significant[at - 2]).kind == TokenKind::Ident)
                        .then(|| file.token_text(significant[at - 2]));
                    match head {
                        Some(head) => targets.extend(project.qualified(head, name)),
                        None => targets.extend(project.bare(file, name)),
                    }
                }
                for d in targets {
                    let target = def_node[d];
                    if target != node {
                        uses[node].push(target);
                        used_by[target].push(node);
                    }
                }
            }
        }
        Self {
            base,
            def_node,
            node_def,
            uses,
            used_by,
        }
    }

    fn roots(
        &self,
        project: &Project,
        tests: bool,
        allowed: &HashSet<usize>,
    ) -> Vec<(usize, &'static str)> {
        let mut roots = vec![];
        for (f, file) in project.files.iter().enumerate() {
            for i in 0..file.syntax.items.len() {
                let node = self.base[f] + i;
                if !file.parse_ok {
                    roots.push((node, "in a file that does not parse"));
                } else if self.node_def[node].is_none() {
                    roots.push((node, "a hook the runtime calls"));
                }
            }
        }
        for (d, def) in project.defs.iter().enumerate() {
            let file = &project.files[def.file];
            let package = &project.packages[file.package];
            let reason =
                if file.module == package.entry_module && def.name == package.entry_function {
                    "the package entry"
                } else if def.test {
                    if !tests {
                        continue;
                    }
                    "a test"
                } else if def.public && !package.is_local() {
                    "public interface of a published package"
                } else if package.named.contains(&def.name) {
                    "named in hirsel.hcfg"
                } else if allowed.contains(&d) {
                    "kept by an allow directive"
                } else {
                    continue;
                };
            roots.push((self.def_node[d], reason));
        }
        roots
    }

    /// For every node, the node that first reached it (itself for a root), or `None`.
    fn reach(&self, roots: &[(usize, &'static str)]) -> Vec<Option<usize>> {
        let mut from = vec![None; self.uses.len()];
        let mut queue = VecDeque::new();
        for (root, _) in roots {
            if from[*root].is_none() {
                from[*root] = Some(*root);
                queue.push_back(*root);
            }
        }
        while let Some(node) = queue.pop_front() {
            for next in &self.uses[node] {
                if from[*next].is_none() {
                    from[*next] = Some(node);
                    queue.push_back(*next);
                }
            }
        }
        from
    }
}

fn is_text(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::String
            | TokenKind::RawLine
            | TokenKind::RawLineContinuation
            | TokenKind::FormatStart
            | TokenKind::FormatMiddle
            | TokenKind::FormatEnd
    )
}

/// Every `head.name` pair of adjacent names in a text.
fn dotted(text: &str) -> Vec<(&str, &str)> {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    let mut pairs = vec![];
    let mut previous: Option<&str> = None;
    let mut rest = text;
    while let Some(start) = rest.find(name) {
        let word = &rest[start..];
        let end = word.find(|c| !name(c)).unwrap_or(word.len());
        let (word, after) = word.split_at(end);
        if let Some(head) = previous.filter(|_| start == 1 && rest.starts_with('.')) {
            pairs.push((head, word));
        }
        previous = Some(word);
        rest = after;
    }
    pairs
}

pub struct Dead {
    pub findings: Vec<Finding>,
    /// Definitions an `allow DEAD-1` directive alone keeps alive.
    pub kept: HashSet<usize>,
}

fn describe(project: &Project, def: &Def) -> String {
    let file = &project.files[def.file];
    format!("{}.{}", file.module, def.name)
}

fn reportable(project: &Project, def: &Def) -> bool {
    let file = &project.files[def.file];
    file.parse_ok && !project.packages[file.package].is_vendored()
}

/// `allowed`: definitions an `allow DEAD-1` directive covers.
pub fn analyze(project: &Project, production: bool, allowed: &HashSet<usize>) -> Dead {
    let graph = Graph::build(project);
    let none = HashSet::new();
    let unkept = graph.reach(&graph.roots(project, true, &none));
    let kept: HashSet<usize> = allowed
        .iter()
        .copied()
        .filter(|d| unkept[graph.def_node[*d]].is_none())
        .collect();
    let live = graph.reach(&graph.roots(project, true, allowed));
    let product = graph.reach(&graph.roots(project, false, allowed));
    let mut findings = vec![];
    for (d, def) in project.defs.iter().enumerate() {
        let node = graph.def_node[d];
        if !reportable(project, def) {
            continue;
        }
        let file = &project.files[def.file];
        let noun = if def.public {
            format!("pub {}", def.kind.noun())
        } else {
            def.kind.noun().to_owned()
        };
        if live[node].is_some() {
            if production && product[node].is_none() && !def.test && !file.is_test {
                findings.push(Finding::new(
                    "DEAD-2",
                    def.file,
                    file,
                    def.name_span.0,
                    def.name_span.1,
                    format!("{noun} `{}` is reached only from tests", def.name),
                    "delete it with the tests that call it, or add `// hirsel-lint: allow DEAD-2 -- <why it is kept>` above it",
                ));
            }
            continue;
        }
        let mut users: Vec<usize> = graph.used_by[node].clone();
        users.sort();
        users.dedup();
        let mut finding = if users.is_empty() {
            Finding::new(
                "DEAD-1",
                def.file,
                file,
                def.name_span.0,
                def.name_span.1,
                format!("{noun} `{}` is never referenced", def.name),
                "delete it; if a tool reaches it by name, add `// hirsel-lint: allow DEAD-1 -- <what reaches it>` above it",
            )
        } else {
            let names: Vec<String> = users
                .iter()
                .filter_map(|n| graph.node_def[*n])
                .map(|u| format!("`{}`", describe(project, &project.defs[u])))
                .collect();
            let shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            let more = match names.len().saturating_sub(3) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            Finding::new(
                "DEAD-1",
                def.file,
                file,
                def.name_span.0,
                def.name_span.1,
                format!(
                    "{noun} `{}` is referenced only from unreachable code: {shown}{more}",
                    def.name
                ),
                "delete it together with the unreachable definitions that reference it",
            )
        };
        for user in users.iter().filter_map(|n| graph.node_def[*n]).take(8) {
            let user = &project.defs[user];
            finding.causal.push(Causal {
                site: site(
                    &project.files[user.file],
                    user.name_span.0,
                    user.name_span.1,
                ),
                role: "referenced from unreachable".to_owned(),
            });
        }
        let owned = &file.syntax.items[def.item].owned;
        findings.push(finding.with_fix(
            Applicability::Maybe,
            vec![edit(def.file, file, owned.start, owned.end, "")],
        ));
    }
    Dead { findings, kept }
}

/// Why a definition is live: the chain of uses from a root, or that it is dead.
pub fn why(project: &Project, query: &str) -> Vec<String> {
    let graph = Graph::build(project);
    let roots = graph.roots(project, true, &HashSet::new());
    let with_tests = graph.reach(&roots);
    // A chain from the product explains more than one from a test, so it is shown first.
    let product = graph.reach(&graph.roots(project, false, &HashSet::new()));
    let (module, name) = match query.rsplit_once('.') {
        Some((module, name)) => (Some(module), name),
        None => (None, query),
    };
    let mut out = vec![];
    for (d, def) in project.defs.iter().enumerate() {
        let file = &project.files[def.file];
        if def.name != name || module.is_some_and(|m| m != file.module) {
            continue;
        }
        let at = |def: &Def| {
            let file = &project.files[def.file];
            format!("{}:{}", file.rel, file.line(def.name_span.0))
        };
        let node = graph.def_node[d];
        let live = if product[node].is_some() {
            &product
        } else {
            &with_tests
        };
        if live[node].is_none() {
            out.push(format!(
                "{} ({}) is dead: no root reaches it",
                describe(project, def),
                at(def)
            ));
            continue;
        }
        let mut chain = vec![node];
        while let Some(parent) = live[*chain.last().unwrap()]
            && parent != *chain.last().unwrap()
        {
            chain.push(parent);
        }
        let root = *chain.last().unwrap();
        let reason = roots
            .iter()
            .find(|(n, _)| *n == root)
            .map_or("a root", |(_, reason)| reason);
        out.push(format!("{} ({}) is live:", describe(project, def), at(def)));
        for (depth, n) in chain.iter().rev().enumerate() {
            let label = match graph.node_def[*n] {
                Some(u) => format!(
                    "{} ({})",
                    describe(project, &project.defs[u]),
                    at(&project.defs[u])
                ),
                None => "a runtime hook".to_owned(),
            };
            let note = if depth == 0 {
                format!("  root: {reason}")
            } else {
                String::new()
            };
            out.push(format!("  {}{label}{note}", "  ".repeat(depth)));
        }
    }
    if out.is_empty() {
        out.push(format!("no definition named `{query}` in this workspace"));
    }
    out
}
