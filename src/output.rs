//! How findings are printed, and who is assumed to be reading. A person at a terminal gets
//! colour and the source line; anything else (a pipe, an agent, CI) gets the compact form.
use crate::diag::{Finding, Site};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Human,
    Compact,
    Json,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Color {
    Auto,
    Always,
    Never,
}

/// What the command line asked for; `None` leaves the choice to `Style::resolve`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    pub format: Option<Format>,
    pub color: Option<Color>,
    pub snippets: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Style {
    pub format: Format,
    pub color: bool,
    pub snippets: bool,
}

/// Variables a coding agent or a CI runner sets in the processes it starts. An agent given a
/// pseudo-terminal passes the terminal test, so these are asked first.
const AUTOMATION: [&str; 5] = ["CLAUDECODE", "CURSOR_AGENT", "GEMINI_CLI", "AI_AGENT", "CI"];

impl Style {
    /// Precedence, highest first: a flag, the colour conventions of the environment
    /// (`NO_COLOR`, `TERM=dumb`, `CLICOLOR_FORCE`, `FORCE_COLOR`), a variable that says an
    /// agent or CI is running the command, and last whether stdout is a terminal.
    pub fn resolve(request: Request, terminal: bool, env: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name: &str| env(name).is_some_and(|v| !v.is_empty() && v != "0");
        let person = terminal && !AUTOMATION.iter().any(|name| set(name));
        let format = request.format.unwrap_or(if person {
            Format::Human
        } else {
            Format::Compact
        });
        let color = match request.color.unwrap_or(Color::Auto) {
            Color::Always => true,
            Color::Never => false,
            Color::Auto if format == Format::Json => false,
            Color::Auto if set("NO_COLOR") || env("TERM").as_deref() == Some("dumb") => false,
            Color::Auto if set("CLICOLOR_FORCE") || set("FORCE_COLOR") => true,
            Color::Auto => person,
        };
        Self {
            format,
            color,
            snippets: request.snippets.unwrap_or(format == Format::Human),
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn finding(&self, finding: &Finding) -> String {
        match self.format {
            Format::Human => self.human(finding),
            Format::Compact | Format::Json => self.compact(finding),
        }
    }

    /// The form an agent acts on without opening the file: location, rule, message, help.
    fn compact(&self, finding: &Finding) -> String {
        let at = &finding.primary;
        let mut out = format!(
            "{}:{}:{}: {} {}",
            at.module,
            at.line,
            at.column,
            self.paint(YELLOW, finding.rule),
            finding.message
        );
        if self.snippets {
            let _ = write!(out, "\n  | {}", at.line_text.trim());
        }
        let _ = write!(out, "\n  {}: {}", self.paint(CYAN, "help"), finding.help);
        for causal in &finding.causal {
            let at = &causal.site;
            let _ = write!(
                out,
                "\n  {}: {}:{}:{}",
                causal.role, at.module, at.line, at.column
            );
        }
        out
    }

    fn human(&self, finding: &Finding) -> String {
        let at = &finding.primary;
        let number = at.line.to_string();
        let gutter = " ".repeat(number.len());
        let bar = self.paint(BLUE, "|");
        let mut out = format!(
            "{}{} {}\n{gutter}{} {}:{}:{}",
            self.paint(YELLOW, finding.rule),
            self.paint(BOLD, ":"),
            self.paint(BOLD, &finding.message),
            self.paint(BLUE, "-->"),
            at.module,
            at.line,
            at.column
        );
        if self.snippets {
            let (pad, carets) = underline(at);
            let _ = write!(
                out,
                "\n{gutter} {bar}\n{} {bar} {}\n{gutter} {bar} {pad}{}",
                self.paint(BLUE, &number),
                at.line_text,
                self.paint(YELLOW, &carets)
            );
        }
        let note = |out: &mut String, label: &str, text: &str| {
            let _ = write!(
                out,
                "\n{gutter} {} {}: {text}",
                self.paint(BLUE, "="),
                self.paint(CYAN, label)
            );
        };
        note(&mut out, "help", &finding.help);
        for causal in &finding.causal {
            let at = &causal.site;
            note(
                &mut out,
                &causal.role,
                &format!("{}:{}:{}", at.module, at.line, at.column),
            );
        }
        out.push('\n');
        out
    }

    /// The closing line: what was read and how many findings each rule has.
    pub fn summary(&self, files: usize, definitions: usize, counts: &[(String, usize)]) -> String {
        let total: usize = counts.iter().map(|(_, n)| n).sum();
        let rules: Vec<String> = counts
            .iter()
            .map(|(rule, n)| format!("{rule} {n}"))
            .collect();
        let findings = format!("{total} findings");
        let findings = match total {
            0 => self.paint(GREEN, &findings),
            _ => self.paint(YELLOW, &findings),
        };
        let rules = match rules.is_empty() {
            true => String::new(),
            false => format!(": {}", rules.join(", ")),
        };
        format!("{files} files, {definitions} definitions, {findings}{rules}")
    }
}

const BOLD: &str = "1";
const YELLOW: &str = "1;33";
const BLUE: &str = "1;34";
const CYAN: &str = "36";
const GREEN: &str = "32";

/// The padding that puts carets under a site and the carets themselves. Tabs in the line
/// are kept in the padding so the carets line up however wide a terminal draws a tab; a span
/// that runs past its first line is underlined to the end of that line.
fn underline(site: &Site) -> (String, String) {
    let mut chars = site.line_text.chars();
    let pad: String = chars
        .by_ref()
        .take(site.column - 1)
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let mut bytes = (site.span.end - site.span.start) as usize;
    let mut width = 0;
    for c in chars {
        if bytes == 0 {
            break;
        }
        bytes = bytes.saturating_sub(c.len_utf8());
        width += 1;
    }
    (pad, "^".repeat(width.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Span;

    fn resolve(request: Request, terminal: bool, env: &[(&str, &str)]) -> Style {
        Style::resolve(request, terminal, |name| {
            env.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    fn style(format: Format, color: bool, snippets: bool) -> Style {
        Style {
            format,
            color,
            snippets,
        }
    }

    #[test]
    fn a_terminal_is_a_person_and_a_pipe_is_not() {
        let none = Request::default();
        assert_eq!(resolve(none, true, &[]), style(Format::Human, true, true));
        assert_eq!(
            resolve(none, false, &[]),
            style(Format::Compact, false, false)
        );
    }

    #[test]
    fn an_agent_on_a_terminal_reads_the_compact_form() {
        for name in AUTOMATION {
            assert_eq!(
                resolve(Request::default(), true, &[(name, "1")]),
                style(Format::Compact, false, false),
                "{name}"
            );
        }
        assert_eq!(
            resolve(Request::default(), true, &[("CI", "0")]).format,
            Format::Human
        );
    }

    #[test]
    fn the_environment_decides_colour_and_a_flag_overrides_it() {
        let none = Request::default();
        assert!(!resolve(none, true, &[("NO_COLOR", "1")]).color);
        assert!(!resolve(none, true, &[("TERM", "dumb")]).color);
        assert!(resolve(none, false, &[("FORCE_COLOR", "1")]).color);
        assert!(!resolve(none, false, &[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]).color);
        let always = Request {
            color: Some(Color::Always),
            ..none
        };
        assert!(resolve(always, false, &[("NO_COLOR", "1")]).color);
        let json = Request {
            format: Some(Format::Json),
            ..none
        };
        assert!(!resolve(json, true, &[]).color);
    }

    #[test]
    fn flags_override_what_was_detected() {
        let request = Request {
            format: Some(Format::Human),
            color: None,
            snippets: Some(false),
        };
        assert_eq!(
            resolve(request, false, &[("CLAUDECODE", "1")]),
            style(Format::Human, false, false)
        );
    }

    #[test]
    fn carets_sit_under_the_span() {
        let site = |line_text: &str, column, start, end| Site {
            module: String::new(),
            span: Span { start, end },
            line: 1,
            column,
            line_text: line_text.to_owned(),
        };
        let (pad, carets) = underline(&site("\tlet é = 1u64", 10, 10, 14));
        assert_eq!((pad.as_str(), carets.as_str()), ("\t        ", "^^^^"));
        // A span that continues on later lines stops at the end of its first.
        let (_, carets) = underline(&site("fn f() {", 4, 3, 90));
        assert_eq!(carets, "^^^^^");
        let (_, carets) = underline(&site("x", 2, 1, 1));
        assert_eq!(carets, "^");
    }
}
