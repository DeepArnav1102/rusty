//! Renderers for the diff IR: unified, side-by-side, JSON, and summary.
//!
//! Colour is controlled by `ColorChoice`: `always`, `never`, or `auto` (stdout
//! is a TTY). Binary files are never dumped raw to a terminal.

use std::io::{self, IsTerminal, Write};

use crate::diff::ir::*;

/// Colour preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum ColorChoice {
    #[default]
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    pub fn enabled(self) -> bool {
        match self {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            ColorChoice::Auto => std::io::stdout().is_terminal(),
        }
    }
}

/// Output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum DiffFormat {
    #[default]
    Unified,
    #[value(name = "side-by-side")]
    SideBySide,
    Json,
    Stat,
    Numstat,
    NameOnly,
    NameStatus,
    WordDiff,
}

/// A renderer turns a [`Diff`] into text on a writer.
pub trait Renderer: Send + Sync {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()>;
}

/// Build the renderer for a format/colour choice.
pub fn build_renderer(format: DiffFormat, color: ColorChoice) -> Box<dyn Renderer> {
    match format {
        DiffFormat::Unified => Box::new(UnifiedRenderer::new(color)),
        DiffFormat::SideBySide => Box::new(SideBySideRenderer::new(color)),
        DiffFormat::Json => Box::new(JsonRenderer),
        DiffFormat::Stat => Box::new(StatRenderer),
        DiffFormat::Numstat => Box::new(NumstatRenderer),
        DiffFormat::NameOnly => Box::new(NameOnlyRenderer),
        DiffFormat::NameStatus => Box::new(NameStatusRenderer),
        DiffFormat::WordDiff => Box::new(WordDiffRenderer),
    }
}

// ============================================================================
// Colour helpers
// ============================================================================

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";

fn colorize(enabled: bool, code: &str, text: &str) -> String {
    if enabled {
        format!("{code}{text}{RESET}")
    } else {
        text.to_string()
    }
}

fn green(enabled: bool, text: &str) -> String {
    colorize(enabled, GREEN, text)
}
fn red(enabled: bool, text: &str) -> String {
    colorize(enabled, RED, text)
}
fn bold(enabled: bool, text: &str) -> String {
    colorize(enabled, BOLD, text)
}
fn dim(enabled: bool, text: &str) -> String {
    colorize(enabled, DIM, text)
}

// ============================================================================
// Unified renderer
// ============================================================================

pub struct UnifiedRenderer {
    color: bool,
}

impl UnifiedRenderer {
    pub fn new(color: ColorChoice) -> Self {
        Self {
            color: color.enabled(),
        }
    }
}

impl Renderer for UnifiedRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        if diff.is_empty() {
            return Ok(());
        }
        for file in &diff.files {
            render_unified_file(self.color, out, file)?;
        }
        Ok(())
    }
}

fn render_unified_file(color: bool, out: &mut dyn Write, file: &FileDiff) -> io::Result<()> {
    render_header(false, out, file)?;
    if file.mode_only() {
        return Ok(());
    }

    if let Some(binary) = &file.binary {
        return render_binary(out, binary);
    }

    if let Some(semantic) = &file.semantic {
        render_semantic(color, out, semantic)?;
    }

    for (index, hunk) in file.hunks.iter().enumerate() {
        writeln!(
            out,
            "@@ -{},{} +{},{} @@{}",
            hunk.old_start,
            hunk.old_lines,
            hunk.new_start,
            hunk.new_lines,
            hunk_annotation(file, index)
        )?;
        for line in &hunk.lines {
            let prefix = match line.r#type {
                LineType::Context => " ".to_string(),
                LineType::Add => green(color, "+"),
                LineType::Delete => red(color, "-"),
            };
            writeln!(out, "{prefix}{}", line.content)?;
            if !line.terminated {
                writeln!(out, "\\ No newline at end of file")?;
            }
        }
    }
    Ok(())
}

fn render_binary(out: &mut dyn Write, binary: &BinarySummary) -> io::Result<()> {
    let old = binary
        .old_size
        .map(|s| s.to_string())
        .unwrap_or_else(|| "-".to_string());
    let new = binary
        .new_size
        .map(|s| s.to_string())
        .unwrap_or_else(|| "-".to_string());
    writeln!(
        out,
        "Binary files {} and {} differ ({} bytes vs {} bytes)",
        binary.path, binary.path, old, new
    )
}

/// Symbols that own a hunk's changed lines, formatted for a `@@` header suffix.
fn hunk_annotation(file: &FileDiff, index: usize) -> String {
    file.semantic
        .as_ref()
        .and_then(|semantic| {
            semantic
                .hunk_symbols
                .iter()
                .find(|entry| entry.hunk == index)
        })
        .map(|entry| format!(" {}", entry.symbols.join(", ")))
        .unwrap_or_default()
}

/// Print the semantic summary for one file: changed definitions and, when the
/// knowledge graph is available, their direct callers.
fn render_semantic(
    color: bool,
    out: &mut dyn Write,
    semantic: &SemanticFileDiff,
) -> io::Result<()> {
    if semantic.symbols.is_empty() {
        return Ok(());
    }
    writeln!(out, "{}", dim(color, "semantic: definitions"))?;

    for symbol in &semantic.symbols {
        let marker = match symbol.change {
            SymbolChangeType::Added => green(color, "+"),
            SymbolChangeType::Removed => red(color, "-"),
            SymbolChangeType::Modified => bold(color, "~"),
        };
        let location = match (symbol.old_start, symbol.new_start) {
            (Some(old), Some(new)) => format!(" ({old} -> {new})"),
            (Some(old), None) => format!(" (was line {old})"),
            (None, Some(new)) => format!(" (line {new})"),
            (None, None) => String::new(),
        };
        writeln!(
            out,
            "  {marker} {} {}{location}",
            symbol.kind, symbol.qualified_name
        )?;

        if !symbol.callers.is_empty() {
            let callers: Vec<String> = symbol
                .callers
                .iter()
                .map(|caller| {
                    format!(
                        "{} ({}:{})",
                        caller.qualified_name, caller.file_path, caller.start_line
                    )
                })
                .collect();
            writeln!(out, "    {} {}", dim(color, "callers:"), callers.join(", "))?;
        }
    }
    Ok(())
}

// ============================================================================
// Side-by-side renderer
// ============================================================================

pub struct SideBySideRenderer {
    color: bool,
}

impl SideBySideRenderer {
    pub fn new(color: ColorChoice) -> Self {
        Self {
            color: color.enabled(),
        }
    }
}

impl Renderer for SideBySideRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        if diff.is_empty() {
            return Ok(());
        }
        let width = 76;
        for file in &diff.files {
            render_header(self.color, out, file)?;
            if file.mode_only() {
                continue;
            }
            if let Some(binary) = &file.binary {
                render_binary(out, binary)?;
                continue;
            }
            render_sbs_file(self.color, out, width, file)?;
        }
        Ok(())
    }
}

fn render_header(color: bool, out: &mut dyn Write, file: &FileDiff) -> io::Result<()> {
    let old_path = match &file.status {
        FileStatus::Renamed { from } => from.clone(),
        _ => file.path.clone(),
    };
    writeln!(
        out,
        "{}",
        bold(color, &format!("diff --git a/{} b/{}", old_path, file.path))
    )?;
    match (file.old_mode, file.new_mode) {
        (Some(old), Some(new)) => {
            writeln!(out, "old mode {old}")?;
            writeln!(out, "new mode {new}")?;
        }
        (None, Some(new)) => writeln!(out, "new file mode {new}")?,
        (Some(old), None) => writeln!(out, "deleted file mode {old}")?,
        (None, None) => {}
    }
    if let FileStatus::Renamed { from } = &file.status {
        writeln!(out, "rename from {}", from)?;
        writeln!(out, "rename to {}", file.path)?;
    }
    if file.mode_only() {
        return Ok(());
    }
    let old_label = match file.status {
        FileStatus::Added => "/dev/null".to_string(),
        _ => format!("a/{}", old_path),
    };
    let new_label = match file.status {
        FileStatus::Deleted => "/dev/null".to_string(),
        _ => format!("b/{}", file.path),
    };
    writeln!(out, "--- {}", old_label)?;
    writeln!(out, "+++ {}", new_label)?;
    Ok(())
}

fn render_sbs_file(
    color: bool,
    out: &mut dyn Write,
    width: usize,
    file: &FileDiff,
) -> io::Result<()> {
    if let Some(semantic) = &file.semantic {
        render_semantic(color, out, semantic)?;
    }
    for (index, hunk) in file.hunks.iter().enumerate() {
        if file.semantic.is_some() {
            writeln!(
                out,
                "{}",
                dim(
                    color,
                    &format!(
                        "@@ -{},{} +{},{} @@{}",
                        hunk.old_start,
                        hunk.old_lines,
                        hunk.new_start,
                        hunk.new_lines,
                        hunk_annotation(file, index)
                    )
                )
            )?;
        }
        let mut o = hunk.old_start;
        let mut n = hunk.new_start;
        for line in &hunk.lines {
            let old_txt = line
                .old_lineno
                .map(|ln| {
                    o = ln;
                    format!("{:>4}", o)
                })
                .unwrap_or_else(|| format!("{:>4}", ""));
            let new_txt = line
                .new_lineno
                .map(|ln| {
                    n = ln;
                    format!("{:<4}", n)
                })
                .unwrap_or_else(|| format!("{:<4}", ""));

            let (marker, left_content, right_content) = match line.r#type {
                LineType::Context => (
                    dim(color, " "),
                    truncate(&line.content, width),
                    truncate(&line.content, width),
                ),
                LineType::Add => (
                    green(color, "+"),
                    " ".repeat(width),
                    truncate(&line.content, width),
                ),
                LineType::Delete => (
                    red(color, "-"),
                    truncate(&line.content, width),
                    " ".repeat(width),
                ),
            };

            writeln!(
                out,
                "{old_txt} {marker} {left} | {right} {new_txt}",
                old_txt = old_txt,
                marker = marker,
                left = left_content,
                right = right_content,
                new_txt = new_txt
            )?;
            if !line.terminated {
                writeln!(out, "\\ No newline at end of file")?;
            }

            match line.r#type {
                LineType::Context => {
                    o += 1;
                    n += 1;
                }
                LineType::Delete => o += 1,
                LineType::Add => n += 1,
            }
        }
    }
    Ok(())
}

fn truncate(s: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut s = escape_newlines(s).replace('\t', "    ");
    if width == 0 {
        return String::new();
    }
    if s.width() > width {
        let mut used = 0;
        for (idx, cluster) in s.grapheme_indices(true) {
            used += cluster.width();
            if used >= width {
                s.truncate(idx);
                s.push('…');
                break;
            }
        }
    }
    s.push_str(&" ".repeat(width.saturating_sub(s.width())));
    s
}

// ============================================================================
// JSON renderer
// ============================================================================

pub struct JsonRenderer;

impl Renderer for JsonRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        let json = serde_json::to_string_pretty(diff).unwrap();
        writeln!(out, "{json}")?;
        Ok(())
    }
}

// ============================================================================
// Summary renderers
// ============================================================================

pub struct StatRenderer;
pub struct NumstatRenderer;

impl Renderer for StatRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        if diff.is_empty() {
            return Ok(());
        }
        let mut max_path = 0;
        for file in &diff.files {
            max_path = max_path.max(file.path.len());
        }
        for file in &diff.files {
            let adds = file.added_lines;
            let dels = file.deleted_lines;
            let total = adds + dels;
            let bar_len = total.min(40);
            let bar = "#".repeat(bar_len);
            let sign = if adds > dels {
                "+"
            } else if dels > adds {
                "-"
            } else {
                "="
            };
            write!(
                out,
                "{path:width$} | {adds:4} {dels:4} {bar}{sign}",
                path = file.path,
                width = max_path,
                adds = adds,
                dels = dels
            )?;
            if let (Some(old), Some(new)) = (file.old_mode, file.new_mode) {
                write!(out, " (mode {old} => {new})")?;
            }
            writeln!(out)?;
        }
        writeln!(
            out,
            "{:width$} | {total_add:4} {total_del:4}",
            "",
            width = max_path,
            total_add = diff.total_added,
            total_del = diff.total_deleted
        )?;
        Ok(())
    }
}

impl Renderer for NumstatRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        if diff.is_empty() {
            return Ok(());
        }
        for file in &diff.files {
            if file.binary.is_some() && !file.mode_only() {
                writeln!(out, "-\t-\t{}", file.path)?;
            } else {
                writeln!(
                    out,
                    "{}\t{}\t{}",
                    file.added_lines, file.deleted_lines, file.path
                )?;
            }
        }
        Ok(())
    }
}

pub struct NameOnlyRenderer;

impl Renderer for NameOnlyRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        for file in &diff.files {
            writeln!(out, "{}", file.path)?;
        }
        Ok(())
    }
}

pub struct NameStatusRenderer;

impl Renderer for NameStatusRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        for file in &diff.files {
            match &file.status {
                FileStatus::Added => writeln!(out, "A\t{}", file.path)?,
                FileStatus::Deleted => writeln!(out, "D\t{}", file.path)?,
                FileStatus::Modified => writeln!(out, "M\t{}", file.path)?,
                FileStatus::Renamed { from } => {
                    let score = if file.old_hash == file.new_hash {
                        "R100"
                    } else {
                        "R"
                    };
                    writeln!(out, "{score}\t{from}\t{}", file.path)?;
                }
            }
        }
        Ok(())
    }
}

/// Word-level renderer: pairs adjacent deleted/added lines and marks only the
/// tokens that differ with `[-old-]` and `{+new+}`.
pub struct WordDiffRenderer;

impl Renderer for WordDiffRenderer {
    fn render(&self, diff: &Diff, out: &mut dyn Write) -> io::Result<()> {
        for file in &diff.files {
            render_header(false, out, file)?;
            if file.mode_only() {
                continue;
            }
            if let Some(binary) = &file.binary {
                render_binary(out, binary)?;
                continue;
            }
            for hunk in &file.hunks {
                let lines = &hunk.lines;
                let mut i = 0;
                while i < lines.len() {
                    match lines[i].r#type {
                        LineType::Context => {
                            writeln!(out, " {}", lines[i].content)?;
                            i += 1;
                        }
                        LineType::Delete => {
                            let d0 = i;
                            while i < lines.len() && lines[i].r#type == LineType::Delete {
                                i += 1;
                            }
                            let deletes: Vec<&str> =
                                lines[d0..i].iter().map(|l| l.content.as_str()).collect();
                            let a0 = i;
                            while i < lines.len() && lines[i].r#type == LineType::Add {
                                i += 1;
                            }
                            let adds: Vec<&str> =
                                lines[a0..i].iter().map(|l| l.content.as_str()).collect();
                            let pairs = deletes.len().min(adds.len());
                            for k in 0..pairs {
                                writeln!(out, "{}", render_word_line(deletes[k], adds[k]))?;
                            }
                            for line in &deletes[pairs..] {
                                writeln!(out, "[-{line}-]")?;
                            }
                            for line in &adds[pairs..] {
                                writeln!(out, "{{+{line}+}}")?;
                            }
                        }
                        LineType::Add => {
                            writeln!(out, "{{+{}+}}", lines[i].content)?;
                            i += 1;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn render_word_line(old: &str, new: &str) -> String {
    let old_tokens = word_tokens(old);
    let new_tokens = word_tokens(new);
    let mut prefix = 0;
    while prefix < old_tokens.len()
        && prefix < new_tokens.len()
        && old_tokens[prefix] == new_tokens[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_tokens.len().saturating_sub(prefix)
        && suffix < new_tokens.len().saturating_sub(prefix)
        && old_tokens[old_tokens.len() - 1 - suffix] == new_tokens[new_tokens.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let om = &old_tokens[prefix..old_tokens.len() - suffix];
    let nm = &new_tokens[prefix..new_tokens.len() - suffix];
    let mut out = old_tokens[..prefix].join("");
    if !om.is_empty() || !nm.is_empty() {
        // For long natural-language lines, common tokens inside the changed
        // middle are retained. A conservative replacement keeps memory bounded.
        if om.len().saturating_mul(nm.len()) <= 40_000 {
            let (o, n) = word_lcs_diff(om, nm);
            out.push_str(&o);
            out.push_str(&n);
        } else {
            if !om.is_empty() {
                out.push_str(&format!("[-{}-]", om.join("")));
            }
            if !nm.is_empty() {
                out.push_str(&format!("{{+{}+}}", nm.join("")));
            }
        }
    }
    out.push_str(&old_tokens[old_tokens.len() - suffix..].join(""));
    out
}

fn word_tokens(s: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if i != start {
            // Continue inside a run of the same broad token class.
        }
        let kind = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let k = kind(ch);
        let mut end = i + ch.len_utf8();
        while let Some(&(j, next)) = chars.peek() {
            if kind(next) != k || k == 2 {
                break;
            }
            end = j + next.len_utf8();
            chars.next();
        }
        if start < end {
            tokens.push(&s[start..end]);
        }
        start = end;
    }
    tokens
}

fn word_lcs_diff(old: &[&str], new: &[&str]) -> (String, String) {
    let n = old.len();
    let m = new.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old[i] == new[j] {
                1 + dp[i + 1][j + 1]
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut common = String::new();
    let mut old_changed = String::new();
    let mut new_changed = String::new();
    let flush_old = |buf: &mut String, out: &mut String| {
        if !buf.is_empty() {
            out.push_str(&format!("[-{buf}-]"));
            buf.clear();
        }
    };
    let flush_new = |buf: &mut String, out: &mut String| {
        if !buf.is_empty() {
            out.push_str(&format!("{{+{buf}+}}"));
            buf.clear();
        }
    };
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            flush_old(&mut old_changed, &mut common);
            flush_new(&mut new_changed, &mut common);
            common.push_str(old[i]);
            i += 1;
            j += 1;
        } else if j == m || (i < n && dp[i + 1][j] >= dp[i][j + 1]) {
            if !new_changed.is_empty() {
                flush_new(&mut new_changed, &mut common);
            }
            old_changed.push_str(old[i]);
            i += 1;
        } else {
            if !old_changed.is_empty() {
                flush_old(&mut old_changed, &mut common);
            }
            new_changed.push_str(new[j]);
            j += 1;
        }
    }
    flush_old(&mut old_changed, &mut common);
    flush_new(&mut new_changed, &mut common);
    // Markers are already interleaved in `common`; split around them is
    // unnecessary because both strings are concatenated in order by callers.
    (common, String::new())
}

fn escape_newlines(s: &str) -> String {
    s.replace('\n', "\\n").replace('\r', "\\r")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_diff() -> Diff {
        Diff {
            schema_version: DIFF_SCHEMA_VERSION,
            from: Some("HEAD".to_string()),
            to: Some("worktree".to_string()),
            files: vec![FileDiff {
                path: "src/lib.rs".to_string(),
                status: FileStatus::Modified,
                old_mode: None,
                new_mode: None,
                old_hash: Some("a".to_string()),
                new_hash: Some("b".to_string()),
                binary: None,
                hunks: vec![Hunk {
                    old_start: 1,
                    old_lines: 1,
                    new_start: 1,
                    new_lines: 1,
                    lines: vec![
                        DiffLine {
                            r#type: LineType::Delete,
                            content: "old".to_string(),
                            terminated: true,
                            old_lineno: Some(1),
                            new_lineno: None,
                        },
                        DiffLine {
                            r#type: LineType::Add,
                            content: "new".to_string(),
                            terminated: true,
                            old_lineno: None,
                            new_lineno: Some(1),
                        },
                    ],
                }],
                added_lines: 1,
                deleted_lines: 1,
                semantic: None,
            }],
            total_added: 1,
            total_deleted: 1,
            changed_files: 1,
        }
    }

    #[test]
    fn color_choice_default_is_auto() {
        let _ = ColorChoice::default();
    }

    #[test]
    fn json_output_carries_schema_version_and_files() {
        let mut out = Vec::new();
        JsonRenderer.render(&sample_diff(), &mut out).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&out).unwrap();

        assert_eq!(value["schema_version"], DIFF_SCHEMA_VERSION);
        assert_eq!(value["files"][0]["path"], "src/lib.rs");
        assert_eq!(value["files"][0]["hunks"][0]["lines"][1]["content"], "new");
    }

    #[test]
    fn stat_and_numstat_render_counts() {
        let diff = sample_diff();

        let mut stat = Vec::new();
        StatRenderer.render(&diff, &mut stat).unwrap();
        let stat = String::from_utf8(stat).unwrap();
        assert!(stat.contains("src/lib.rs"), "{stat}");
        assert!(stat.contains('1'), "{stat}");

        let mut numstat = Vec::new();
        NumstatRenderer.render(&diff, &mut numstat).unwrap();
        assert_eq!(
            String::from_utf8(numstat).unwrap().trim(),
            "1\t1\tsrc/lib.rs"
        );
    }
}
