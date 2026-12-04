//! A structural read of `hirsel.hcfg`: only the fields the linter needs, taken from the
//! data tree the compiler's own parser builds. Nothing is validated; `hirsel check` does that.
use hirsel_core_syntax::{Item, NodeId, NodeKind, TokenKind, parse_data};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct Package {
    pub name: String,
    pub dir: PathBuf,
    /// `(file, module)` rows of `sources`.
    pub sources: Vec<(String, String)>,
    /// `(file, module)` rows of `tests.sources`.
    pub tests: Vec<(String, String)>,
    /// Modules of `foreign`: their files hold only `pub fn` headers (FFI-2).
    pub foreign: BTreeSet<String>,
    pub entry_module: String,
    pub entry_function: String,
    /// `(alias, package name)` for every dependency that names a package.
    pub dependencies: Vec<(String, String)>,
    /// Every name-shaped piece of every string in the manifest. A definition one of them
    /// names may be reached by the toolchain (test runs, exports, schemas), so it is a root.
    pub named: BTreeSet<String>,
}

impl Package {
    /// Only a registry name can be published (packages.md): `local/NAME` has no consumer
    /// outside its workspace, so its `pub` items are not an external interface.
    pub fn is_local(&self) -> bool {
        self.name.starts_with("local/")
    }
    pub fn last_component(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }
    pub fn is_vendored(&self) -> bool {
        self.dir.components().any(|c| c.as_os_str() == "vendor")
    }
}

pub struct Workspace {
    /// False when the root manifest is a single `Package`.
    pub members: bool,
    pub root: PathBuf,
    pub packages: Vec<Package>,
}

struct Data<'a> {
    item: Item<'a>,
}

impl Data<'_> {
    fn kind(&self, n: NodeId) -> NodeKind {
        self.item.tree.node(n).kind
    }
    fn children(&self, n: NodeId) -> &[NodeId] {
        self.item.tree.children(n)
    }
    fn token_text(&self, n: NodeId) -> Option<&str> {
        self.item
            .tree
            .node(n)
            .token
            .map(|t| self.item.tree.token_text(self.item.text, t))
    }
    fn string(&self, n: NodeId) -> Option<String> {
        let token = self.item.tree.node(n).token?;
        if self.kind(n) != NodeKind::Literal
            || self.item.tree.tokens[token.0 as usize].kind != TokenKind::String
        {
            return None;
        }
        let text = self.token_text(n)?;
        Some(text[1..text.len() - 1].to_owned())
    }
    /// The value of a labelled argument of a constructor call, with `Some(..)` unwrapped.
    fn field(&self, call: NodeId, label: &str) -> Option<NodeId> {
        let arg = self.children(call).iter().copied().find(|c| {
            self.kind(*c) == NodeKind::LabelledArgument && self.token_text(*c) == Some(label)
        })?;
        let value = *self.children(arg).first()?;
        Some(self.unwrap_some(value))
    }
    fn unwrap_some(&self, n: NodeId) -> NodeId {
        if self.kind(n) == NodeKind::Call {
            let children = self.children(n);
            if children.len() == 2 && self.token_text(children[0]) == Some("Some") {
                return children[1];
            }
        }
        n
    }
    fn constructor(&self, n: NodeId) -> Option<String> {
        if self.kind(n) != NodeKind::Call {
            return None;
        }
        let callee = *self.children(n).first()?;
        let tokens = self.item.tree.node(callee).origin.tokens.clone();
        let last = tokens.end.checked_sub(1)?;
        Some(
            self.item
                .tree
                .token_text(self.item.text, hirsel_core_syntax::TokenId(last))
                .to_owned(),
        )
    }
    fn rows(&self, list: NodeId) -> Vec<(String, String)> {
        self.children(list)
            .iter()
            .filter(|row| self.kind(**row) == NodeKind::Tuple)
            .filter_map(|row| {
                let cells = self.children(*row);
                Some((self.string(*cells.first()?)?, self.string(*cells.get(1)?)?))
            })
            .collect()
    }
    fn strings(&self, n: NodeId, out: &mut Vec<String>) {
        if let Some(s) = self.string(n) {
            out.push(s);
        }
        for c in self.children(n) {
            self.strings(*c, out);
        }
    }
    fn package(&self, call: NodeId, dir: &Path) -> Package {
        let text = |label: &str| self.field(call, label).and_then(|n| self.string(n));
        let mut package = Package {
            name: text("name").unwrap_or_else(|| "local/app".to_owned()),
            dir: dir.to_owned(),
            entry_module: "main".to_owned(),
            entry_function: "main".to_owned(),
            ..Package::default()
        };
        if let Some(sources) = self.field(call, "sources") {
            package.sources = self.rows(sources);
        }
        if let Some(tests) = self.field(call, "tests")
            && let Some(sources) = self.field(tests, "sources")
        {
            package.tests = self.rows(sources);
        }
        if let Some(foreign) = self.field(call, "foreign") {
            package.foreign = self
                .children(foreign)
                .iter()
                .filter(|row| self.kind(**row) == NodeKind::Tuple)
                .filter_map(|row| self.string(*self.children(*row).first()?))
                .collect();
        }
        if let Some(program) = self.field(call, "program") {
            let part = |label: &str| self.field(program, label).and_then(|n| self.string(n));
            if let Some(module) = part("module") {
                package.entry_module = module;
            }
            if let Some(function) = part("function") {
                package.entry_function = function;
            }
        }
        if let Some(dependencies) = self.field(call, "dependencies") {
            for row in self.children(dependencies) {
                let cells = self.children(*row);
                let (Some(alias), Some(target)) = (
                    cells.first().and_then(|c| self.string(*c)),
                    cells.get(1).copied(),
                ) else {
                    continue;
                };
                let name = self
                    .field(target, "package")
                    .and_then(|n| self.string(n))
                    .unwrap_or_else(|| alias.clone());
                package.dependencies.push((alias, name));
            }
        }
        let mut strings = vec![];
        self.strings(call, &mut strings);
        for s in strings {
            for piece in s.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                if !piece.is_empty() {
                    package.named.insert(piece.to_owned());
                }
            }
        }
        package
    }
}

fn read(dir: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = dir.join("hirsel.hcfg");
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

impl Workspace {
    /// Load the workspace or single package rooted at `root`.
    pub fn load(root: &Path) -> Result<Self, String> {
        let bytes = read(root)?.ok_or_else(|| {
            format!(
                "{}: no hirsel.hcfg here; pass a workspace or package directory, or .hirsel files",
                root.display()
            )
        })?;
        let refused = |dir: &Path| format!("{}: hirsel.hcfg does not parse", dir.display());
        let syntax = parse_data(&bytes).map_err(|_| refused(root))?;
        let data = Data {
            item: syntax.item(),
        };
        let top = data.item.root;
        let mut packages = vec![];
        let members = data.constructor(top).as_deref() == Some("Workspace");
        match data.constructor(top).as_deref() {
            Some("Package") => packages.push(data.package(top, root)),
            Some("Workspace") => {
                if let Some(package) = data.field(top, "root_package") {
                    packages.push(data.package(package, root));
                }
                let members = data.field(top, "members");
                let members = members.map(|n| data.children(n)).unwrap_or_default();
                for member in members.iter().filter_map(|n| data.string(*n)) {
                    let dir = root.join(&member);
                    let bytes = read(&dir)?
                        .ok_or_else(|| format!("{}: member has no hirsel.hcfg", dir.display()))?;
                    let syntax = parse_data(&bytes).map_err(|_| refused(&dir))?;
                    let data = Data {
                        item: syntax.item(),
                    };
                    packages.push(data.package(data.item.root, &dir));
                }
            }
            _ => {
                return Err(format!(
                    "{}: hirsel.hcfg is neither a Package nor a Workspace",
                    root.display()
                ));
            }
        }
        Ok(Self {
            members,
            root: root.to_owned(),
            packages,
        })
    }
}
