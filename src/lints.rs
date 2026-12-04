//! The idiom rules, in one walk per item that carries the expected type downward exactly
//! where the language says an expected type exists (language.md, LANG-11 "sources of an
//! expected type"). Anything the walk cannot prove gets no expectation and no report.
use crate::diag::{Finding, edit};
use crate::project::{DefKind, Project};
use crate::rules::Applicability;
use crate::source::{SourceFile, is_numeric_type, kind, numeric};
use hirsel_core_syntax::{Item, NodeId, NodeKind, TokenKind};

/// What fixes the type of a literal reached by the walk.
#[derive(Clone)]
enum Expect {
    /// A written numeric type; the suffix is redundant when it is the same type.
    Exact(String, String),
    /// A place or operand whose type the program already fixed, whatever it is: a suffixed
    /// literal checked against it can only carry that same type.
    Fixed(String),
}

struct Walk<'a> {
    project: &'a Project,
    index: usize,
    file: &'a SourceFile,
    item: Item<'a>,
    /// The enclosing function's declared result type, when numeric and not inside a closure.
    result: Option<String>,
    out: &'a mut Vec<Finding>,
}

const TYPES: [NodeKind; 7] = [
    NodeKind::TypePath,
    NodeKind::UnitType,
    NodeKind::GroupType,
    NodeKind::TupleType,
    NodeKind::CallableType,
    NodeKind::ScopedCallableType,
    NodeKind::OwnCallableType,
];

/// Operators whose two operands have one type (LANG-21). Shifts are left out: the count
/// has its own type.
const SAME_TYPE: [&str; 16] = [
    "+", "-", "*", "/", "%", "&", "|", "^", "==", "!=", "<", "<=", ">", ">=", "..", "..=",
];
const COMPOUND: [&str; 10] = ["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>"];
const COMPOUND_ASSIGN: [&str; 9] = ["=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="];

pub fn run(project: &Project, out: &mut Vec<Finding>) {
    for (index, file) in project.files.iter().enumerate() {
        if !file.parse_ok || project.packages[file.package].is_vendored() {
            continue;
        }
        for item in file.syntax.items() {
            let mut walk = Walk {
                project,
                index,
                file,
                item,
                result: None,
                out,
            };
            walk.item();
        }
    }
}

impl Walk<'_> {
    fn kind(&self, n: NodeId) -> NodeKind {
        kind(&self.item, n)
    }
    fn children(&self, n: NodeId) -> &[NodeId] {
        self.item.tree.children(n)
    }
    fn op(&self, n: NodeId) -> &str {
        self.item
            .tree
            .node(n)
            .token
            .map_or("", |t| self.file.token_text(t.0))
    }
    fn numeric_type(&self, n: NodeId) -> Option<String> {
        (self.kind(n) == NodeKind::TypePath)
            .then(|| self.file.spelling(&self.item, n))
            .filter(|t| is_numeric_type(t))
    }

    fn item(&mut self) {
        let root = self.item.root;
        match self.kind(root) {
            NodeKind::Function => {
                let result = self
                    .children(root)
                    .iter()
                    .find(|c| self.kind(**c) == NodeKind::ResultType)
                    .and_then(|r| self.children(*r).first().copied())
                    .and_then(|t| self.numeric_type(t));
                self.result = result.clone();
                for c in self.children(root).to_vec() {
                    if self.kind(c) == NodeKind::Block {
                        let expect = result.clone().map(|t| {
                            Expect::Exact(t.clone(), format!("the declared result type `{t}`"))
                        });
                        self.expr(c, expect);
                    }
                }
            }
            _ => self.expr(root, None),
        }
    }

    /// A declaration `name: T = init`: the initializer is checked against `T`.
    fn declaration(&mut self, n: NodeId) {
        let children = self.children(n).to_vec();
        let ty = children.iter().find(|c| TYPES.contains(&self.kind(**c)));
        let expect = ty
            .and_then(|t| self.numeric_type(*t))
            .map(|t| Expect::Exact(t.clone(), format!("the declared type `{t}`")));
        let init = children
            .iter()
            .skip(1)
            .rfind(|c| !TYPES.contains(&self.kind(**c)))
            .copied();
        for c in children {
            if Some(c) == init {
                self.expr(c, expect.clone());
            } else if !TYPES.contains(&self.kind(c)) {
                self.expr(c, None);
            }
        }
    }

    fn expr(&mut self, n: NodeId, expect: Option<Expect>) {
        match self.kind(n) {
            NodeKind::Literal => self.literal(n, expect),
            NodeKind::Constant | NodeKind::Let | NodeKind::LetMut => self.declaration(n),
            NodeKind::Group => self.pass(n, expect),
            NodeKind::Unary if matches!(self.op(n), "-" | "~") => self.pass(n, expect),
            NodeKind::Block => {
                self.pushed_lists(n);
                let children = self.children(n).to_vec();
                let last = children.len().saturating_sub(1);
                for (i, c) in children.into_iter().enumerate() {
                    if i == last && self.kind(c) == NodeKind::ExpressionStatement {
                        self.pass(c, expect.clone());
                    } else {
                        self.expr(c, None);
                    }
                }
            }
            NodeKind::If => {
                for c in self.children(n).to_vec() {
                    match self.kind(c) {
                        NodeKind::Block | NodeKind::If => self.expr(c, expect.clone()),
                        _ => self.expr(c, None),
                    }
                }
            }
            NodeKind::Match => {
                for c in self.children(n).to_vec() {
                    if self.kind(c) != NodeKind::Arm {
                        self.expr(c, None);
                        continue;
                    }
                    let parts = self.children(c).to_vec();
                    let last = parts.len().saturating_sub(1);
                    for (i, part) in parts.into_iter().enumerate() {
                        self.expr(
                            part,
                            if i == last && i > 0 {
                                expect.clone()
                            } else {
                                None
                            },
                        );
                    }
                }
            }
            NodeKind::Return => {
                let expect = self
                    .result
                    .clone()
                    .map(|t| Expect::Exact(t.clone(), format!("the declared result type `{t}`")));
                self.pass(n, expect);
            }
            NodeKind::Closure | NodeKind::ScopedClosure => {
                let saved = self.result.take();
                self.pass(n, None);
                self.result = saved;
            }
            NodeKind::Ascription => {
                let children = self.children(n).to_vec();
                let expect = children
                    .iter()
                    .find_map(|c| self.numeric_type(*c))
                    .map(|t| Expect::Exact(t.clone(), format!("the ascribed type `{t}`")));
                for c in children {
                    if !TYPES.contains(&self.kind(c)) {
                        self.expr(c, expect.clone());
                    }
                }
            }
            NodeKind::Index => {
                let children = self.children(n).to_vec();
                for (i, c) in children.into_iter().enumerate() {
                    let expect = (i == 1)
                        .then(|| Expect::Exact("u64".to_owned(), "the index position".to_owned()));
                    self.expr(c, expect);
                }
            }
            NodeKind::Assign => self.assign(n),
            NodeKind::Binary => self.binary(n),
            NodeKind::Call => self.call(n),
            _ => self.pass(n, None),
        }
    }

    fn pass(&mut self, n: NodeId, expect: Option<Expect>) {
        for c in self.children(n).to_vec() {
            self.expr(c, expect.clone());
        }
    }

    /// The literal an operand is, looking through parentheses and a sign.
    fn peel(&self, mut n: NodeId) -> NodeId {
        while self.kind(n) == NodeKind::Group
            || (self.kind(n) == NodeKind::Unary && matches!(self.op(n), "-" | "~"))
        {
            match self.children(n).first() {
                Some(c) => n = *c,
                None => break,
            }
        }
        n
    }
    fn suffixed(&self, n: NodeId) -> bool {
        let n = self.peel(n);
        self.kind(n) == NodeKind::Literal
            && self.item.tree.node(n).token.is_some_and(|t| {
                numeric(self.file.token_text(t.0), self.file.token(t.0).kind).is_some()
            })
    }
    /// LANG-21: an unsuffixed number, or operators and parentheses over only those.
    fn literal_operand(&self, n: NodeId) -> bool {
        match self.kind(n) {
            NodeKind::Literal => self.item.tree.node(n).token.is_some_and(|t| {
                let token = self.file.token(t.0).kind;
                matches!(token, TokenKind::Integer | TokenKind::Float)
                    && numeric(self.file.token_text(t.0), token).is_none()
            }),
            NodeKind::Group | NodeKind::Unary | NodeKind::Binary => {
                let children = self.children(n);
                !children.is_empty() && children.iter().all(|c| self.literal_operand(*c))
            }
            _ => false,
        }
    }
    /// A place the program already typed: a path, a field of one, an element of one.
    fn place(&self, n: NodeId) -> bool {
        match self.kind(n) {
            NodeKind::Path => true,
            NodeKind::Projection | NodeKind::Index => {
                self.children(n).first().is_some_and(|c| self.place(*c))
            }
            _ => false,
        }
    }

    fn binary(&mut self, n: NodeId) {
        let &[left, right] = self.children(n) else {
            return self.pass(n, None);
        };
        if !SAME_TYPE.contains(&self.op(n)) {
            return self.pass(n, None);
        }
        if self.suffixed(right) && !self.literal_operand(left) {
            self.expr(left, None);
            self.expr(right, Some(Expect::Fixed("the left operand".to_owned())));
        } else if self.suffixed(left) && self.place(right) {
            self.expr(left, Some(Expect::Fixed("the right operand".to_owned())));
            self.expr(right, None);
        } else {
            self.pass(n, None);
        }
    }

    fn assign(&mut self, n: NodeId) {
        let &[place, value] = self.children(n) else {
            return self.pass(n, None);
        };
        let op = self.op(n).to_owned();
        self.expr(place, None);
        let typed = self.place(place) && COMPOUND_ASSIGN.contains(&op.as_str());
        self.expr(
            value,
            typed.then(|| Expect::Fixed("the assigned place".to_owned())),
        );
        if op == "=" && self.kind(place) == NodeKind::Path && self.kind(value) == NodeKind::Binary {
            self.restated(n, place, value);
        }
    }

    /// OP-1: `q = q op e`.
    fn restated(&mut self, assign: NodeId, place: NodeId, value: NodeId) {
        let &[left, right] = self.children(value) else {
            return;
        };
        let op = self.op(value).to_owned();
        if !COMPOUND.contains(&op.as_str())
            || self.kind(left) != NodeKind::Path
            || self.file.spelling(&self.item, left) != self.file.spelling(&self.item, place)
        {
            return;
        }
        let (start, end) = self.file.node_span(&self.item, assign);
        let (_, place_end) = self.file.node_span(&self.item, place);
        let (right_start, _) = self.file.node_span(&self.item, right);
        if self.file.has_comment(place_end, right_start) {
            return;
        }
        let name = self.file.node_text(&self.item, place).to_owned();
        let rest = self.file.node_text(&self.item, right).to_owned();
        let finding = Finding::new(
            "OP-1",
            self.index,
            self.file,
            start,
            end,
            format!("assignment restates its place `{name}`"),
            format!("write `{name} {op}= {rest}`"),
        )
        .with_fix(
            Applicability::Safe,
            vec![edit(
                self.index,
                self.file,
                place_end,
                right_start,
                &format!(" {op}= "),
            )],
        );
        self.out.push(finding);
    }

    fn call(&mut self, n: NodeId) {
        let children = self.children(n).to_vec();
        let Some((callee, args)) = children.split_first() else {
            return;
        };
        let mut expects: Vec<Option<Expect>> = vec![None; args.len()];
        if self.kind(*callee) == NodeKind::Path {
            let segments: Vec<&str> = self
                .file
                .significant(&self.item, *callee)
                .into_iter()
                .filter(|t| self.file.token(*t).kind == TokenKind::Ident)
                .map(|t| self.file.token_text(t))
                .collect();
            let candidates: Vec<usize> = match segments.as_slice() {
                [name] => self.project.bare(self.file, name).collect(),
                [.., head, name] => self.project.qualified(head, name).collect(),
                [] => vec![],
            };
            let spelled = self.file.spelling(&self.item, *callee);
            if spelled == "string.from" && candidates.is_empty() {
                self.string_from(n, args);
            }
            // Every function the callee can name must agree, or nothing is claimed.
            let signatures: Option<Vec<&Vec<Option<String>>>> = candidates
                .iter()
                .map(|d| &self.project.defs[*d])
                .map(|d| {
                    (d.kind == DefKind::Function)
                        .then_some(d.params.as_ref())
                        .flatten()
                })
                .collect();
            if let Some(signatures) = signatures.filter(|s| !s.is_empty())
                && signatures.iter().all(|s| s.len() == args.len())
                && args.iter().all(|a| {
                    !matches!(
                        self.kind(*a),
                        NodeKind::LabelledArgument
                            | NodeKind::BytesArgument
                            | NodeKind::StepsArgument
                    )
                })
            {
                for (i, expect) in expects.iter_mut().enumerate() {
                    let first = &signatures[0][i];
                    if let Some(ty) = first
                        && signatures.iter().all(|s| &s[i] == first)
                    {
                        *expect = Some(Expect::Exact(
                            ty.clone(),
                            format!("the parameter type `{ty}` of `{spelled}`"),
                        ));
                    }
                }
            }
        } else {
            self.expr(*callee, None);
        }
        for (arg, expect) in args.iter().zip(expects) {
            self.expr(*arg, expect);
        }
    }

    /// STR-1: `string.from("..")`.
    fn string_from(&mut self, call: NodeId, args: &[NodeId]) {
        let &[arg] = args else { return };
        let is_string = self.kind(arg) == NodeKind::Literal
            && self
                .item
                .tree
                .node(arg)
                .token
                .is_some_and(|t| self.file.token(t.0).kind == TokenKind::String);
        let (start, end) = self.file.node_span(&self.item, call);
        if !is_string || self.file.has_comment(start, end) {
            return;
        }
        let literal = self.file.node_text(&self.item, arg).to_owned();
        let finding = Finding::new(
            "STR-1",
            self.index,
            self.file,
            start,
            end,
            "`string.from` copies a literal that is already a `String`",
            format!("write the literal itself: `{literal}`"),
        )
        .with_fix(
            Applicability::Maybe,
            vec![edit(self.index, self.file, start, end, &literal)],
        );
        self.out.push(finding);
    }

    /// The single identifier a path or binding is, when it is nothing more.
    fn name(&self, n: NodeId) -> Option<&str> {
        match self.file.significant(&self.item, n).as_slice() {
            [t] if self.file.token(*t).kind == TokenKind::Ident => Some(self.file.token_text(*t)),
            _ => None,
        }
    }
    /// A call of the core library's `list.NAME`, which no workspace definition can also be.
    fn core_list_call(&self, n: NodeId, name: &str) -> bool {
        self.kind(n) == NodeKind::Call
            && self.children(n).first().is_some_and(|callee| {
                self.kind(*callee) == NodeKind::Path
                    && self.file.spelling(&self.item, *callee) == format!("list.{name}")
            })
            && self.project.qualified("list", name).next().is_none()
    }
    /// The value pushed by the statement `list.push(mut NAME, value)`, when `value` does not
    /// mention `NAME`: such a value could not be evaluated before the list exists.
    fn pushed(&self, statement: NodeId, name: &str) -> Option<NodeId> {
        let &[call] = self.children(statement) else {
            return None;
        };
        if !matches!(
            self.kind(statement),
            NodeKind::ExpressionStatement | NodeKind::Discard
        ) || !self.core_list_call(call, "push")
        {
            return None;
        }
        let &[_, list, value] = self.children(call) else {
            return None;
        };
        let lent = self.kind(list) == NodeKind::Unary
            && self.op(list) == "mut"
            && matches!(self.children(list), &[place] if self.name(place) == Some(name));
        let plain = !matches!(
            self.kind(value),
            NodeKind::LabelledArgument | NodeKind::BytesArgument | NodeKind::StepsArgument
        );
        let free = self
            .file
            .significant(&self.item, value)
            .into_iter()
            .all(|t| self.file.token_text(t) != name);
        (lent && plain && free).then_some(value)
    }

    /// LIST-1: `let mut xs: List[T] = list.new()` and the pushes that directly follow it.
    fn pushed_lists(&mut self, block: NodeId) {
        let statements = self.children(block).to_vec();
        for (i, statement) in statements.iter().enumerate() {
            if self.kind(*statement) != NodeKind::LetMut {
                continue;
            }
            let &[binding, ty, init] = self.children(*statement) else {
                continue;
            };
            let Some(name) = self.name(binding).map(str::to_owned) else {
                continue;
            };
            let list_type = match self.kind(ty) {
                NodeKind::TypeArguments => self
                    .children(ty)
                    .first()
                    .is_some_and(|head| self.file.spelling(&self.item, *head) == "List"),
                NodeKind::TypePath => {
                    self.file.spelling(&self.item, ty) == "Bytes"
                        && self.project.bare(self.file, "Bytes").next().is_none()
                }
                _ => false,
            };
            if !list_type || !self.core_list_call(init, "new") || self.children(init).len() != 1 {
                continue;
            }
            let values: Vec<NodeId> = statements[i + 1..]
                .iter()
                .map_while(|s| self.pushed(*s, &name))
                .collect();
            if values.is_empty() {
                continue;
            }
            let (start, end) = self.file.node_span(&self.item, *statement);
            let (init_start, init_end) = self.file.node_span(&self.item, init);
            let (first, _) = self.file.node_span(&self.item, statements[i + 1]);
            // The last push without its `;`, which goes on separating what follows.
            let (_, last) = self
                .file
                .node_span(&self.item, self.children(statements[i + values.len()])[0]);
            let texts: Vec<&str> = values
                .iter()
                .map(|v| self.file.node_text(&self.item, *v))
                .collect();
            let count = values.len();
            let flat = format!("[{}]", texts.join(", "));
            let mut finding = Finding::new(
                "LIST-1",
                self.index,
                self.file,
                start,
                end,
                format!(
                    "`{name}` is an empty list filled by {count} push{} that a list literal states at once",
                    if count == 1 { "" } else { "es" }
                ),
                if flat.len() <= 60 {
                    format!(
                        "write `{}{flat}`",
                        &self.file.text()[start as usize..init_start as usize]
                    )
                } else {
                    format!(
                        "write the {count} pushed values as one literal `[.., ..]` and delete the pushes"
                    )
                },
            );
            // A comment closing the declaration's line stays there. Any other comment speaks
            // of a push and has no place in the literal, so the rewrite is left to the author.
            let trailing = self
                .file
                .tokens()
                .iter()
                .find(|t| t.kind.is_trivia() && t.span.start >= end && t.span.end <= first)
                .filter(|t| self.file.line(t.span.start) == self.file.line(end) && end == init_end)
                .map(|t| t.span.end);
            let cut = trailing.unwrap_or(init_end);
            let clean = !self.file.has_comment(cut.max(end), first);
            if clean && !self.file.has_comment(start, end) && !self.file.has_comment(first, last) {
                let line = self.file.line_text(self.file.line(start));
                let indent = &line[..line.len() - line.trim_start().len()];
                let literal = wrap(&texts, self.file.column(init_start), indent);
                finding = finding.with_fix(
                    Applicability::Maybe,
                    vec![
                        edit(self.index, self.file, init_start, init_end, &literal),
                        edit(self.index, self.file, cut, last, ""),
                    ],
                );
            }
            self.out.push(finding);
        }
    }

    /// LIT-1.
    fn literal(&mut self, n: NodeId, expect: Option<Expect>) {
        let (Some(expect), Some(token)) = (expect, self.item.tree.node(n).token) else {
            return;
        };
        let token_kind = self.file.token(token.0).kind;
        let text = self.file.token_text(token.0);
        let Some(number) = numeric(text, token_kind) else {
            return;
        };
        if !number.stands_alone(token_kind) {
            return;
        }
        let source = match expect {
            Expect::Exact(ty, source) if ty == number.suffix => source,
            Expect::Exact(..) => return,
            Expect::Fixed(source) => source,
        };
        let span = self.file.token(token.0).span;
        let finding = Finding::new(
            "LIT-1",
            self.index,
            self.file,
            span.start,
            span.end,
            format!(
                "suffix on `{text}` is redundant: {source} already types it as `{}`",
                number.suffix
            ),
            format!("write `{}`", number.value),
        )
        .with_fix(
            Applicability::Safe,
            vec![edit(
                self.index,
                self.file,
                span.start,
                span.end,
                number.value,
            )],
        );
        self.out.push(finding);
    }
}

/// Widest line the formatter leaves alone.
const WIDTH: usize = 100;

/// `[a, b, c]` starting at `column`, continued on lines indented past `indent` when it would
/// run over the line width.
fn wrap(elements: &[&str], column: usize, indent: &str) -> String {
    let mut out = String::from("[");
    let mut at = column;
    for (i, element) in elements.iter().enumerate() {
        let last = i + 1 == elements.len();
        let width = element.chars().count() + 1;
        if i > 0 && at + 1 + width > WIDTH && !element.contains('\n') {
            out.push('\n');
            out.push_str(indent);
            out.push_str("    ");
            at = indent.chars().count() + 4;
        } else if i > 0 {
            out.push(' ');
            at += 1;
        }
        out.push_str(element);
        out.push(if last { ']' } else { ',' });
        at += width;
    }
    out
}
