use super::App;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{self, Clear, ClearType},
};
use std::io::{self, Write};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const BLUE: Color = Color::AnsiValue(75);
const MINT: Color = Color::AnsiValue(78);
const FAINT: Color = Color::AnsiValue(245);
const LINE: Color = Color::AnsiValue(240);
const GOLD: Color = Color::AnsiValue(179);
const TEXT: Color = Color::Reset;

// Never allow terminal commands or directional overrides from a project, model
// or tool. Preserve actual newlines in code reviews and show invisible controls.
fn clean(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\n' => out.push(c),
            '\t' => out.push_str("    "),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => out.extend(c.escape_unicode()),
            c if c.is_control() => out.extend(c.escape_default()),
            _ => out.push(c),
        }
    }
    out
}

fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for c in s.chars() {
        let n = c.width().unwrap_or(0);
        if c == '\n' || used + n > width {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        if c != '\n' {
            used += n;
            line.push(c);
        }
    }
    lines.push(line);
    lines
}

fn put(buf: &mut Vec<u8>, x: usize, y: usize, color: Color, s: &str) -> io::Result<()> {
    queue!(buf, MoveTo(x as u16, y as u16), SetForegroundColor(color), Print(s), ResetColor)
}

/// Text in one color, bold or not.
type Span = (Color, bool, String);

fn row(buf: &mut Vec<u8>, x: usize, y: usize, spans: &[Span]) -> io::Result<()> {
    queue!(buf, MoveTo(x as u16, y as u16))?;
    for (color, bold, s) in spans {
        if *bold {
            queue!(buf, SetAttribute(Attribute::Bold))?;
        }
        // ResetColor also ends bold.
        queue!(buf, SetForegroundColor(*color), Print(s), ResetColor)?;
    }
    Ok(())
}

fn pair<'a>(s: &'a str, mark: &str) -> Option<(&'a str, &'a str)> {
    let rest = s.strip_prefix(mark)?;
    let end = rest.find(mark).filter(|&n| n > 0)?;
    Some((&rest[..end], &rest[end + mark.len()..]))
}

// `code` and **bold**, as in Desktop.
fn inline(mut s: &str, color: Color, bold: bool, out: &mut Vec<Span>) {
    while let Some(c) = s.chars().next() {
        if let Some((code, rest)) = pair(s, "`") {
            out.push((GOLD, bold, code.into()));
            s = rest;
        } else if let Some((strong, rest)) = pair(s, "**") {
            inline(strong, color, true, out);
            s = rest;
        } else {
            match out.last_mut() {
                Some((c0, b0, text)) if *c0 == color && *b0 == bold => text.push(c),
                _ => out.push((color, bold, c.into())),
            }
            s = &s[c.len_utf8()..];
        }
    }
}

// A list marker and the item's text.
fn item(s: &str) -> Option<(String, &str)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, rest) = if digits > 0 {
        (format!("{}.", &s[..digits]), s[digits..].strip_prefix(['.', ')'])?)
    } else {
        ("•".into(), s.strip_prefix(['-', '*', '+'])?)
    };
    let text = rest.trim_start();
    (text.len() < rest.len()).then_some((marker, text))
}

// Wrap styled text by cell width. The first line starts with `lead` and the
// others with `hang`. With `words` a line ends at a space where it can. Code
// breaks anywhere, like `wrap`.
fn flow(lead: &Span, spans: Vec<Span>, hang: &Span, width: usize, words: bool) -> Vec<Vec<Span>> {
    type Cell = (Color, bool, char);
    let cells = |span: &Span| span.2.chars().map(|c| (span.0, span.1, c)).collect::<Vec<Cell>>();
    let wide = |cells: &[Cell]| cells.iter().map(|c| c.2.width().unwrap_or(0)).sum::<usize>();
    let mut lines = vec![cells(lead)];
    // Where the line's own text starts, and where its last word does.
    let (mut text, mut word) = (lines[0].len(), None);
    let mut used = wide(&lines[0]);
    for cell in spans.iter().flat_map(cells) {
        let n = cell.2.width().unwrap_or(0);
        // The second pass breaks inside a word that is longer than a line.
        for _ in 0..2 {
            let line = lines.last_mut().unwrap();
            if used + n <= width || line.len() == text {
                break;
            }
            let rest = if cell.2 == ' ' { Vec::new() } else { word.take().map(|at| line.split_off(at)).unwrap_or_default() };
            let mut next = cells(hang);
            text = next.len();
            next.extend(rest);
            used = wide(&next);
            lines.push(next);
            word = None;
        }
        let line = lines.last_mut().unwrap();
        // A space that ends a line is not carried to the next one.
        if words && cell.2 == ' ' && line.len() == text && lines.len() > 1 {
            continue;
        }
        used += n;
        let line = lines.last_mut().unwrap();
        line.push(cell);
        if words && cell.2 == ' ' {
            word = Some(line.len());
        }
    }
    let join = |line: Vec<Cell>| {
        let mut spans: Vec<Span> = Vec::new();
        for (color, bold, c) in line {
            match spans.last_mut() {
                Some((c0, b0, text)) if *c0 == color && *b0 == bold => text.push(c),
                _ => spans.push((color, bold, c.into())),
            }
        }
        spans
    };
    lines.into_iter().map(join).collect()
}

// Plain text, wrapped at words.
fn prose(text: &str, color: Color, width: usize) -> Vec<Vec<Span>> {
    let none = (color, false, String::new());
    text.split('\n').flat_map(|line| flow(&none, vec![(color, false, line.into())], &none, width, true)).collect()
}

// The Markdown subset Desktop renders: code fences, headings, lists and
// paragraphs. Only model replies use it. Code under review stays verbatim.
fn markdown(text: &str, width: usize) -> Vec<Vec<Span>> {
    let mut lines = Vec::new();
    let mut fenced = false;
    for line in text.split('\n') {
        let body = line.trim_start();
        if body.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let mut spans = Vec::new();
        let mut hang = (TEXT, false, String::new());
        let mut lead = hang.clone();
        let level = body.bytes().take_while(|b| *b == b'#').count();
        if fenced {
            hang = (LINE, false, "│ ".into());
            lead = hang.clone();
            spans.push((GOLD, false, line.into()));
        } else if (1..=6).contains(&level) && body[level..].starts_with(' ') {
            inline(body[level..].trim(), BLUE, true, &mut spans);
        } else if let Some((marker, text)) = item(body) {
            let indent = line[..line.len() - body.len()].width().min(width / 3);
            lead = (BLUE, false, format!("{}{marker} ", " ".repeat(indent)));
            hang.2 = " ".repeat(indent + marker.width() + 1);
            inline(text, TEXT, false, &mut spans);
        } else {
            inline(line, TEXT, false, &mut spans);
        }
        lines.extend(flow(&lead, spans, &hang, width, !fenced));
    }
    lines
}

fn clip(s: &str, width: usize) -> String {
    let mut s = clean(s).replace('\n', " ");
    if s.width() > width {
        let mut used = 0;
        s = s
            .chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0);
                used < width
            })
            .collect();
        s.push('…');
    }
    s
}

impl App {
    pub(super) fn draw(&mut self) -> io::Result<()> {
        let (cols, rows) = terminal::size()?;
        let (cols, rows) = (cols as usize, rows as usize);
        let mut out = Vec::new();
        queue!(out, Hide, Clear(ClearType::All))?;
        if cols < 24 || rows < 10 {
            put(&mut out, 0, 0, BLUE, &clip("Resize for Cody", cols.saturating_sub(1)))?;
            return io::stdout().write_all(&out);
        }
        let width = (cols - 4).min(104);
        let left = (cols - width) / 2;
        let end = left + width;

        let top = if rows > 16 { 1 } else { 0 };
        put(&mut out, left, top, BLUE, "◆  Cody")?;
        let dir = clip(&self.directory, (width / 3).min(30));
        put(&mut out, left + 9, top, FAINT, &dir)?;
        let model = clip(&self.model, width.saturating_sub(11 + dir.width()));
        put(&mut out, end - model.width(), top, FAINT, &model)?;

        let input_width = width - 4;
        let draft = clean(&self.editor.text.iter().collect::<String>());
        let before = clean(&self.editor.text[..self.editor.cursor].iter().collect::<String>());
        let mut prefix = wrap(&before, input_width);
        if prefix.last().unwrap().width() >= input_width {
            prefix.push(String::new());
        }
        let (cx, cy) = (prefix.last().unwrap().width(), prefix.len() - 1);
        let mut editor = wrap(&draft, input_width);
        if cy >= editor.len() {
            editor.push(String::new());
        }
        let reviewing = self.pending.is_some();
        let height = if reviewing { 1 } else { editor.len().min((rows / 4).clamp(1, 6)) };
        let start = top + 2;
        // The command menu opens under the draft. A long one scrolls and counts its rows.
        let menu = self.menu();
        let pick = self.pick.min(menu.len().saturating_sub(1));
        let room = (rows - height - 5 - start).min(7);
        let shown = if menu.len() <= room { menu.len() } else { room - 1 };
        let below = if menu.len() <= room { shown } else { room };
        let bar = rows - height - 4 - below;
        let visible = bar - start;
        if self.messages.is_empty() && visible >= 6 && width >= 40 {
            let art = [
                "╭───────╮   ▄▀▀▀         █     ",
                "│  ❯‿╹  │   █    ▄▀▄ ▄▀▀█ █  █",
                "╰─── ▬ ─╯   ▀▄▄▄ ▀▄▀ ▀▄▄█ ▀▄▄█",
                "                            ▄▀",
            ];
            let x = left + (width - art[0].width()) / 2;
            for (i, s) in art.iter().enumerate() {
                put(&mut out, x, start + (visible - 4) / 2 + i, BLUE, s)?;
            }
            let tips = clip(&format!("v{}  ·  / commands  ·  Alt+Enter new line  ·  Ctrl+C quit", env!("CARGO_PKG_VERSION")), width);
            if visible >= 8 {
                put(&mut out, left + (width - tips.width()) / 2, start + (visible - 4) / 2 + 5, FAINT, &tips)?;
            }
        } else {
            let mut lines: Vec<Vec<Span>> = Vec::new();
            for (role, text) in self.messages.iter().rev() {
                let accent = match *role {
                    "You" => MINT,
                    "Python" | "Notice" => GOLD,
                    "Error" => Color::Red,
                    "Result" => FAINT,
                    _ => BLUE,
                };
                let color = if *role == "Result" { FAINT } else { TEXT };
                let text = clean(text);
                // Code and its output keep their columns. Everything else wraps at words.
                let body = match *role {
                    "Cody" => markdown(&text, width - 2),
                    "Python" | "Result" => wrap(&text, width - 2).into_iter().map(|s| vec![(color, false, s)]).collect(),
                    _ => prose(&text, color, width - 2),
                };
                lines.push(Vec::new());
                lines.extend(body.into_iter().rev().map(|mut spans| {
                    spans.insert(0, (TEXT, false, "  ".into()));
                    spans
                }));
                lines.push(vec![(accent, false, role.to_string())]);
                if lines.len() >= visible + self.scroll {
                    break;
                }
            }
            self.scroll = self.scroll.min(lines.len().saturating_sub(visible));
            for (i, spans) in lines.iter().skip(self.scroll).take(visible).rev().enumerate() {
                row(&mut out, left, start + i, spans)?;
            }
        }

        let rule = "─".repeat(width);
        let tint = if reviewing { GOLD } else { LINE };
        put(&mut out, left, bar, tint, &rule)?;
        put(&mut out, left, bar + height + 1, tint, &rule)?;
        let offset = (cy + 1).saturating_sub(height);
        if reviewing {
            let prompt = if width < 44 { "^Y Run   ^N Deny" } else { "Run Python?    Ctrl+Y  Run    Ctrl+N  Deny" };
            put(&mut out, left + 1, bar + 1, GOLD, prompt)?;
        } else {
            put(&mut out, left, bar + 1, BLUE, "❯")?;
            if draft.is_empty() {
                let prompt = if self.busy { "Steer this task" } else { "Ask Cody" };
                put(&mut out, left + 2, bar + 1, FAINT, prompt)?;
            } else {
                for (i, s) in editor.iter().skip(offset).take(height).enumerate() {
                    put(&mut out, left + 2, bar + i + 1, TEXT, s)?;
                }
            }
        }
        let label = menu.iter().map(|c| c.label.width()).max().unwrap_or(0).min(width / 2);
        let first = (pick + 1).saturating_sub(shown);
        for (i, choice) in menu.iter().enumerate().skip(first).take(shown) {
            let (mark, name, note) = if i == pick { ("→ ", BLUE, BLUE) } else { ("  ", TEXT, FAINT) };
            let name_text = clip(&choice.label, label + 1);
            let pad = " ".repeat(label + 2 - name_text.width());
            let about = clip(&choice.note, width.saturating_sub(label + 5));
            let y = bar + height + 2 + i - first;
            row(&mut out, left, y, &[(BLUE, false, mark.into()), (name, false, name_text + &pad), (note, false, about)])?;
        }
        if below > shown {
            put(&mut out, left + 2, bar + height + 2 + shown, FAINT, &format!("({}/{})", pick + 1, menu.len()))?;
        }
        let hint = if !menu.is_empty() {
            "↑ ↓  Choose    Enter  Accept"
        } else if self.scroll > 0 {
            "PgDn  ↓"
        } else if self.busy {
            "Esc  Cancel"
        } else {
            "/  Commands"
        };
        let status = if self.status.is_empty() { "Ask before running" } else { &self.status };
        let status = match self.images.len() {
            0 => status.to_string(),
            1 => format!("1 image attached  ·  {status}"),
            n => format!("{n} images attached  ·  {status}"),
        };
        let hint = if hint.width() + 12 > width { "" } else { hint };
        put(&mut out, left, rows - 2, if self.busy { BLUE } else { FAINT }, &clip(&status, width - hint.width() - 1))?;
        put(&mut out, end - hint.width(), rows - 2, FAINT, hint)?;
        if !reviewing {
            queue!(out, MoveTo((left + 2 + cx) as u16, (bar + 1 + cy - offset) as u16), Show)?;
        }
        let mut stdout = io::stdout().lock();
        stdout.write_all(&out)?;
        stdout.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_width_and_unsafe_output() {
        assert_eq!(wrap("ab界c\n", 4), ["ab界", "c", ""]);
        assert_eq!(clip("abcd界", 5), "abcd…");
        let shown = clean("x\x1b[2J\r\u{202e}y\nz");
        assert!(!shown.contains(['\x1b', '\r', '\u{202e}']));
        assert!(shown.ends_with("y\nz"));
    }

    #[test]
    fn markdown_replies() {
        let text = |line: &[Span]| line.iter().map(|s| s.2.as_str()).collect::<String>();
        let shown = markdown("# Plan\nUse `cargo test` **now**, not 2 * 3\n- one\n  2) two\n```rust\n**x**\n```\n**open", 40);
        let plain: Vec<_> = shown.iter().map(|l| text(l)).collect();
        assert_eq!(plain, ["Plan", "Use cargo test now, not 2 * 3", "• one", "  2. two", "│ **x**", "**open"]);
        assert_eq!(shown[0], [(BLUE, true, "Plan".into())]);
        assert!(shown[1].contains(&(GOLD, false, "cargo test".into())) && shown[1].contains(&(TEXT, true, "now".into())));
        // Wrapped items align under their text and code keeps its gutter.
        let wrapped: Vec<_> = markdown("- ab界cd\n```\nabcdef", 6).iter().map(|l| text(l)).collect();
        assert_eq!(wrapped, ["• ab界", "  cd", "│ abcd", "│ ef"]);
        // Lines end at a space. Code and a word longer than a line break anywhere.
        let words: Vec<_> = markdown("one two three\n- four five six\nabcdefghijkl mn\n```\na b c d e", 9).iter().map(|l| text(l)).collect();
        assert_eq!(words, ["one two ", "three", "• four ", "  five ", "  six", "abcdefghi", "jkl mn", "│ a b c d", "│  e"]);
        let plain: Vec<_> = prose("to be or not\n\nto be", TEXT, 6).iter().map(|l| text(l)).collect();
        assert_eq!(plain, ["to be ", "or not", "", "to be"]);
    }
}
