use super::App;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    queue,
    style::{Color, Print, ResetColor, SetForegroundColor},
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
        let bar = rows - height - 4;
        let start = top + 2;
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
        } else {
            let mut lines = Vec::new();
            for (role, text) in self.messages.iter().rev() {
                let accent = match *role {
                    "You" => MINT,
                    "Python" | "Notice" => GOLD,
                    "Error" => Color::Red,
                    "Result" => FAINT,
                    _ => BLUE,
                };
                let color = if *role == "Result" { FAINT } else { TEXT };
                lines.push((TEXT, String::new()));
                lines.extend(wrap(&clean(text), width - 2).into_iter().rev().map(|s| (color, format!("  {s}"))));
                lines.push((accent, role.to_string()));
                if lines.len() >= visible + self.scroll {
                    break;
                }
            }
            self.scroll = self.scroll.min(lines.len().saturating_sub(visible));
            for (i, (color, s)) in lines.iter().skip(self.scroll).take(visible).rev().enumerate() {
                put(&mut out, left, start + i, *color, s)?;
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
        let hint = if self.scroll > 0 {
            "PgDn  ↓"
        } else if self.busy {
            "Esc  Cancel"
        } else {
            "/help"
        };
        let status = if self.status.is_empty() { "Ask before running" } else { &self.status };
        put(&mut out, left, rows - 2, if self.busy { BLUE } else { FAINT }, &clip(status, width - hint.width() - 1))?;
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
}
