//! Findings in the compiler's machine shape (diagnostics.md, PROG-7): one rule, one primary
//! site, causal sites, and fixes as edits, so an agent reads lint and check output alike.
use crate::rules::Applicability;
use crate::source::SourceFile;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Site {
    pub module: String,
    pub span: Span,
    pub line: usize,
    pub column: usize,
    pub line_text: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Causal {
    pub site: Site,
    pub role: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Edit {
    pub module: String,
    pub span: Span,
    pub old: String,
    pub text: String,
    #[serde(skip)]
    pub file: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Fix {
    pub applicability: Applicability,
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Finding {
    pub kind: &'static str,
    pub rule: &'static str,
    pub message: String,
    pub help: String,
    pub primary: Site,
    pub causal: Vec<Causal>,
    pub fixes: Vec<Fix>,
    pub explain: String,
    #[serde(skip)]
    pub file: usize,
}

pub fn site(file: &SourceFile, start: u32, end: u32) -> Site {
    let line = file.line(start);
    Site {
        module: file.rel.clone(),
        span: Span { start, end },
        line,
        column: file.column(start),
        line_text: file.line_text(line).to_owned(),
    }
}

pub fn edit(index: usize, file: &SourceFile, start: u32, end: u32, text: &str) -> Edit {
    Edit {
        module: file.rel.clone(),
        span: Span { start, end },
        old: file.text()[start as usize..end as usize].to_owned(),
        text: text.to_owned(),
        file: index,
    }
}

impl Finding {
    pub fn new(
        rule: &'static str,
        index: usize,
        file: &SourceFile,
        start: u32,
        end: u32,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        Self {
            kind: "lint",
            rule,
            message: message.into(),
            help: help.into(),
            primary: site(file, start, end),
            causal: vec![],
            fixes: vec![],
            explain: format!("hirsel-lint explain {rule}"),
            file: index,
        }
    }
    pub fn with_fix(mut self, applicability: Applicability, edits: Vec<Edit>) -> Self {
        let declared = crate::rules::rule(self.rule).and_then(|r| r.fix);
        assert!(
            matches!(
                (declared, applicability),
                (Some(Applicability::Safe), _) | (Some(Applicability::Maybe), Applicability::Maybe)
            ),
            "{} emitted a fix its catalogue entry does not declare",
            self.rule
        );
        self.fixes.push(Fix {
            applicability,
            edits,
        });
        self
    }
    /// One line an agent can act on without opening the file.
    pub fn render(&self) -> String {
        let mut out = format!(
            "{}:{}:{}: {} {}\n  help: {}",
            self.primary.module,
            self.primary.line,
            self.primary.column,
            self.rule,
            self.message,
            self.help
        );
        for causal in &self.causal {
            out.push_str(&format!(
                "\n  {}: {}:{}:{}",
                causal.role, causal.site.module, causal.site.line, causal.site.column
            ));
        }
        out
    }
}
