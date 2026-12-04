//! The linted program: every source of every package, and the index of what each defines.
use crate::manifest::{Package, Workspace};
use crate::source::{Role, SourceFile, child_of_kind, is_numeric_type, kind};
use hirsel_core_syntax::{Item, NodeKind, Symbols};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefKind {
    Function,
    Constant,
    Type,
}

impl DefKind {
    pub fn noun(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Constant => "constant",
            Self::Type => "type",
        }
    }
}

pub struct Def {
    pub file: usize,
    pub item: usize,
    pub name: String,
    pub kind: DefKind,
    pub public: bool,
    pub test: bool,
    pub name_span: (u32, u32),
    /// For a function every argument can be matched to: the numeric type each parameter
    /// declares, if it declares one. `None` for a generic or irregular signature.
    pub params: Option<Vec<Option<String>>>,
}

pub struct Project {
    pub root: PathBuf,
    pub packages: Vec<Package>,
    pub files: Vec<SourceFile>,
    pub defs: Vec<Def>,
    /// False when single files were named: there is no manifest, so no roots and no dead code.
    pub workspace: bool,
    /// `.hirsel` files under a package that no manifest row lists, relative to the root.
    pub unlisted: Vec<String>,
    /// When one member of a workspace was named: the path prefix findings are limited to.
    pub focus: Option<String>,
    by_name: HashMap<String, Vec<usize>>,
    alias: HashMap<String, BTreeSet<usize>>,
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn last_segment(module: &str) -> &str {
    module.rsplit(['.', '/']).next().unwrap_or(module)
}

impl Project {
    pub fn load(paths: &[PathBuf]) -> Result<Self, String> {
        let files_named = !paths.is_empty()
            && paths
                .iter()
                .all(|p| p.extension().is_some_and(|e| e == "hirsel"));
        if files_named {
            return Self::from_files(paths);
        }
        let [root] = paths else {
            return Err("pass one workspace or package directory, or only .hirsel files".into());
        };
        let root = root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        let mut workspace = Workspace::load(&root)?;
        // A member named alone is still judged against its whole workspace: the packages
        // that depend on it hold the uses that keep its `pub` items alive.
        let mut focus = None;
        if !workspace.members {
            let enclosing = root
                .ancestors()
                .skip(1)
                .filter(|dir| dir.join("hirsel.hcfg").exists())
                .filter_map(|dir| Workspace::load(dir).ok())
                .find(|outer| outer.members && outer.packages.iter().any(|p| p.dir == root));
            if let Some(outer) = enclosing {
                focus = Some(format!("{}/", relative(&outer.root, &root)));
                workspace = outer;
            }
        }
        let root = workspace.root.clone();
        let mut project = Self::empty(root.clone(), workspace.packages, true);
        project.focus = focus;
        let mut symbols = Symbols::default();
        let mut listed = BTreeSet::new();
        for package in 0..project.packages.len() {
            let dir = project.packages[package].dir.clone();
            let rows = |rows: &[(String, String)], test: bool| {
                rows.iter()
                    .map(|(file, module)| (dir.join(file), module.clone(), test))
                    .collect::<Vec<_>>()
            };
            let mut all = rows(&project.packages[package].sources, false);
            all.extend(rows(&project.packages[package].tests, true));
            for (path, module, test) in all {
                let path = path.canonicalize().unwrap_or(path);
                if !listed.insert(path.clone()) {
                    continue;
                }
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let rel = relative(&root, &path);
                let role = if test {
                    Role::Test
                } else if project.packages[package].foreign.contains(&module) {
                    Role::Foreign
                } else {
                    Role::Source
                };
                project.files.push(SourceFile::new(
                    path,
                    rel,
                    &text,
                    package,
                    module,
                    role,
                    &mut symbols,
                ));
            }
        }
        let mut on_disk = vec![];
        for package in &project.packages {
            if !package.is_vendored() {
                walk(&package.dir, true, &mut on_disk);
            }
        }
        on_disk.sort();
        on_disk.dedup();
        project.unlisted = on_disk
            .into_iter()
            .filter(|path| !listed.contains(path))
            .map(|path| relative(&root, &path))
            .collect();
        project.index();
        Ok(project)
    }

    fn from_files(paths: &[PathBuf]) -> Result<Self, String> {
        let root = std::env::current_dir().map_err(|e| e.to_string())?;
        let package = Package {
            name: "local/app".to_owned(),
            dir: root.clone(),
            ..Package::default()
        };
        let mut project = Self::empty(root, vec![package], false);
        let mut symbols = Symbols::default();
        for path in paths {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let module = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            project.files.push(SourceFile::new(
                path.clone(),
                path.to_string_lossy().into_owned(),
                &text,
                0,
                module,
                Role::Source,
                &mut symbols,
            ));
        }
        project.index();
        Ok(project)
    }

    fn empty(root: PathBuf, packages: Vec<Package>, workspace: bool) -> Self {
        Self {
            root,
            packages,
            files: vec![],
            defs: vec![],
            workspace,
            unlisted: vec![],
            focus: None,
            by_name: HashMap::new(),
            alias: HashMap::new(),
        }
    }

    fn index(&mut self) {
        let by_package: HashMap<&str, usize> = self
            .packages
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.as_str(), i))
            .collect();
        for (i, package) in self.packages.iter().enumerate() {
            self.alias
                .entry(package.last_component().to_owned())
                .or_default()
                .insert(i);
            for (alias, name) in &package.dependencies {
                if let Some(target) = by_package.get(name.as_str()) {
                    self.alias.entry(alias.clone()).or_default().insert(*target);
                }
            }
        }
        for (f, file) in self.files.iter().enumerate() {
            for (i, item) in file.syntax.items().enumerate() {
                let root = item.tree.node(item.root);
                let def_kind = match root.kind {
                    NodeKind::Function => DefKind::Function,
                    NodeKind::Constant => DefKind::Constant,
                    NodeKind::TypeDecl | NodeKind::ResourceType | NodeKind::ScopedType => {
                        DefKind::Type
                    }
                    _ => continue,
                };
                let Some(name) = root.token else { continue };
                let span = file.token(name.0).span;
                let test = item.tree.children(item.root).iter().any(|c| {
                    kind(&item, *c) == NodeKind::Attribute
                        && item
                            .tree
                            .node(*c)
                            .token
                            .is_some_and(|t| file.token_text(t.0) == "test")
                });
                self.by_name
                    .entry(file.token_text(name.0).to_owned())
                    .or_default()
                    .push(self.defs.len());
                self.defs.push(Def {
                    file: f,
                    item: i,
                    name: file.token_text(name.0).to_owned(),
                    kind: def_kind,
                    public: child_of_kind(&item, item.root, NodeKind::Public).is_some(),
                    test,
                    name_span: (span.start, span.end),
                    params: (def_kind == DefKind::Function)
                        .then(|| parameters(file, &item))
                        .flatten(),
                });
            }
        }
    }

    /// Definitions a bare name can mean: those of the module it is written in.
    pub fn bare(&self, file: &SourceFile, name: &str) -> impl Iterator<Item = usize> {
        self.by_name
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |d| {
                let other = &self.files[self.defs[*d].file];
                other.package == file.package && other.module == file.module
            })
    }

    /// Definitions `head.name` can mean: `name` in any module called `head`, or anywhere in
    /// a package `head` names. Wider than the language's own lookup on purpose: a reference
    /// that might reach a definition keeps it alive.
    pub fn qualified(&self, head: &str, name: &str) -> impl Iterator<Item = usize> {
        let packages = self.alias.get(head);
        self.by_name
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |d| {
                let other = &self.files[self.defs[*d].file];
                last_segment(&other.module) == head
                    || packages.is_some_and(|set| set.contains(&other.package))
            })
    }
}

fn walk(dir: &Path, top: bool, out: &mut Vec<PathBuf>) {
    const SKIPPED: [&str; 4] = ["vendor", "target", "buck-out", "node_modules"];
    if !top && dir.join("hirsel.hcfg").exists() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !name.starts_with('.') && !SKIPPED.contains(&name.as_ref()) {
                walk(&path, false, out);
            }
        } else if name.ends_with(".hirsel") {
            out.push(path.canonicalize().unwrap_or(path));
        }
    }
}

fn parameters(file: &SourceFile, item: &Item<'_>) -> Option<Vec<Option<String>>> {
    if child_of_kind(item, item.root, NodeKind::Generics).is_some() {
        return None;
    }
    let list = child_of_kind(item, item.root, NodeKind::Parameters)?;
    item.tree
        .children(list)
        .iter()
        .map(|p| match kind(item, *p) {
            NodeKind::Parameter | NodeKind::TakeParameter | NodeKind::MutParameter => {
                let ty = child_of_kind(item, *p, NodeKind::TypePath)
                    .map(|t| file.spelling(item, t))
                    .filter(|t| is_numeric_type(t));
                Some(ty)
            }
            _ => None,
        })
        .collect()
}
