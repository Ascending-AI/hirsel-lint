//! One parsed source file and the token and node helpers every pass shares.
use hirsel_core_syntax::{
    Item, NodeId, NodeKind, ParseMode, Symbols, SyntaxFile, Token, TokenId, TokenKind, parse,
};
use std::path::PathBuf;

pub struct SourceFile {
    pub path: PathBuf,
    /// Path relative to the linted root, used in every report.
    pub rel: String,
    pub syntax: SyntaxFile,
    /// False when the parser refused anything: nothing is reported inside the file, but its
    /// names still count as references.
    pub parse_ok: bool,
    /// Where and why the parser first refused, as `line: message`.
    pub refusal: Option<String>,
    pub package: usize,
    pub module: String,
    pub is_test: bool,
    /// `Foreign` for a module the manifest lists under `foreign`: headers without bodies.
    pub mode: ParseMode,
    line_starts: Vec<u32>,
}

/// What the manifest says a file is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Source,
    /// A row of `tests.sources`.
    Test,
    /// A module listed under `foreign`.
    Foreign,
}

impl SourceFile {
    pub fn new(
        path: PathBuf,
        rel: String,
        text: &str,
        package: usize,
        module: String,
        role: Role,
        symbols: &mut Symbols,
    ) -> Self {
        let is_test = role == Role::Test;
        let mode = match role {
            Role::Foreign => ParseMode::Foreign,
            Role::Source | Role::Test => ParseMode::Source,
        };
        let out = parse(text, mode, symbols);
        let parse_ok = out.diagnostics.is_empty()
            && out.resource_refusal.is_none()
            && !out.syntax.items.iter().any(|item| item.has_errors);
        let first = out
            .diagnostics
            .first()
            .map(|d| (d.primary.start, d.message.clone()));
        let mut line_starts = vec![0];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'\n')
                .map(|(i, _)| i as u32 + 1),
        );
        let refusal = first.map(|(offset, message)| {
            format!(
                "{}: {message}",
                line_starts.partition_point(|s| *s <= offset)
            )
        });
        Self {
            path,
            rel,
            syntax: out.syntax,
            parse_ok,
            refusal,
            package,
            module,
            is_test,
            mode,
            line_starts,
        }
    }
    pub fn text(&self) -> &str {
        &self.syntax.source
    }
    pub fn tokens(&self) -> &[Token] {
        &self.syntax.tree.tokens
    }
    pub fn token(&self, t: u32) -> &Token {
        &self.syntax.tree.tokens[t as usize]
    }
    pub fn token_text(&self, t: u32) -> &str {
        self.syntax.tree.token_text(self.text(), TokenId(t))
    }
    /// One-based line of a byte offset.
    pub fn line(&self, offset: u32) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }
    /// One-based column, counted in Unicode scalars as the compiler counts them.
    pub fn column(&self, offset: u32) -> usize {
        let start = self.line_starts[self.line(offset) - 1] as usize;
        self.text()[start..offset as usize].chars().count() + 1
    }
    /// Byte offset where a one-based line starts; the end of the text past the last line.
    pub fn line_start(&self, line: usize) -> u32 {
        self.line_starts
            .get(line - 1)
            .copied()
            .unwrap_or(self.text().len() as u32)
    }
    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts[line - 1] as usize;
        let end = self
            .line_starts
            .get(line)
            .map_or(self.text().len(), |next| *next as usize);
        self.text()[start..end].trim_end_matches(['\n', '\r'])
    }
    /// The significant tokens of a node, comments left out.
    pub fn significant(&self, item: &Item<'_>, node: NodeId) -> Vec<u32> {
        item.tree
            .node(node)
            .origin
            .tokens
            .clone()
            .filter(|t| !self.token(*t).kind.is_trivia())
            .collect()
    }
    /// Absolute byte span of a node, from its first to its last significant token.
    pub fn node_span(&self, item: &Item<'_>, node: NodeId) -> (u32, u32) {
        let tokens = self.significant(item, node);
        match (tokens.first(), tokens.last()) {
            (Some(first), Some(last)) => {
                (self.token(*first).span.start, self.token(*last).span.end)
            }
            _ => (item.file_offset, item.file_offset),
        }
    }
    pub fn node_text(&self, item: &Item<'_>, node: NodeId) -> &str {
        let (start, end) = self.node_span(item, node);
        &self.text()[start as usize..end as usize]
    }
    /// The node's tokens joined without trivia or spacing, for comparing two expressions.
    pub fn spelling(&self, item: &Item<'_>, node: NodeId) -> String {
        self.significant(item, node)
            .into_iter()
            .map(|t| self.token_text(t))
            .collect()
    }
    pub fn has_comment(&self, start: u32, end: u32) -> bool {
        self.tokens()
            .iter()
            .any(|t| t.kind.is_trivia() && t.span.start >= start && t.span.end <= end)
    }
}

pub fn kind(item: &Item<'_>, node: NodeId) -> NodeKind {
    item.tree.node(node).kind
}

pub fn child_of_kind(item: &Item<'_>, node: NodeId, wanted: NodeKind) -> Option<NodeId> {
    item.tree
        .children(node)
        .iter()
        .copied()
        .find(|c| kind(item, *c) == wanted)
}

/// A numeric literal split into the part that carries its value and its type suffix.
pub struct Numeric<'a> {
    pub value: &'a str,
    pub suffix: &'a str,
}

const SUFFIXES: [&str; 10] = [
    "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64",
];

pub fn is_numeric_type(name: &str) -> bool {
    SUFFIXES.contains(&name)
}

/// Split a numeric token (LANG-3). In a hex literal `f` is a digit, so only the integer
/// suffixes can end one.
pub fn numeric(text: &str, token: TokenKind) -> Option<Numeric<'_>> {
    if !matches!(token, TokenKind::Integer | TokenKind::Float) {
        return None;
    }
    let hex = text.starts_with("0x");
    let suffix = SUFFIXES
        .iter()
        .filter(|s| !(hex && s.starts_with('f')))
        .find(|s| text.ends_with(**s))?;
    let value = &text[..text.len() - suffix.len()];
    // `0x1f32` is the hex value 1f32, not `0x1` with a float suffix.
    if value.is_empty() || !value.ends_with(|c: char| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(Numeric { value, suffix })
}

impl Numeric<'_> {
    /// Whether the value keeps its token class without the suffix: `1f64` would become the
    /// integer `1`, which is never a float (LANG-3).
    pub fn stands_alone(&self, token: TokenKind) -> bool {
        token == TokenKind::Integer
            || self.value.contains('.')
            || (!self.value.starts_with("0x") && self.value.contains(['e', 'E']))
    }
}
