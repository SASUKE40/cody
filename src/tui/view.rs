use super::App;
use crossterm::{
    cursor::{Hide, MoveTo, RestorePosition, SavePosition, Show},
    queue,
    style::{Attribute, Color, Colored, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor},
    terminal::{self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate},
};
use std::{
    io::{self, Write},
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const BLUE: Color = Color::AnsiValue(75);
const FAINT: Color = Color::AnsiValue(245);
const LINE: Color = Color::AnsiValue(240);
const GOLD: Color = Color::AnsiValue(179);
const TEXT: Color = Color::Reset;

/// How often the mark of a running task turns.
pub(super) const TICK: Duration = Duration::from_millis(100);
const TURNS: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// A time in few characters: 8s, 1m 05s, 2h 10m.
fn lasted(time: Duration) -> String {
    match time.as_secs() {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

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

// The logo, a letter C as a solid block, two pixels to a cell.
// T is its top, F its front, S a side, L the floor of the opening and D its back.
const LOGO: [&str; 12] = [
    ".TT......",
    "FTTTT....",
    "FFTTTTT..",
    "FFFFTTTTT",
    "FFFFFFTSS",
    "FFDDFFFSS",
    "FFDDLFFS.",
    "FFFLLLL..",
    "FFFFFLLLL",
    "..FFFFFSS",
    "....FFFSS",
    "......FS.",
];

fn logo(buf: &mut Vec<u8>, x: usize, y: usize) -> io::Result<()> {
    // Without color the shades cannot tell two faces apart, so the mark is one
    // solid shape and its opening is left empty.
    let plain = Colored::ansi_color_disabled_memoized();
    let tone = |c: u8| match c {
        b'T' => Some(Color::AnsiValue(153)),
        b'F' => Some(BLUE),
        b'S' => Some(Color::AnsiValue(25)),
        b'L' if !plain => Some(Color::AnsiValue(68)),
        b'D' if !plain => Some(Color::AnsiValue(24)),
        _ => None,
    };
    for (i, rows) in LOGO.chunks(2).enumerate() {
        queue!(buf, MoveTo(x as u16, (y + i) as u16))?;
        for (&a, &b) in rows[0].as_bytes().iter().zip(rows[1].as_bytes()) {
            match (tone(a), tone(b)) {
                (None, None) => queue!(buf, Print(' '))?,
                (Some(a), None) => queue!(buf, SetForegroundColor(a), Print('▀'), ResetColor)?,
                (None, Some(b)) => queue!(buf, SetForegroundColor(b), Print('▄'), ResetColor)?,
                (Some(a), Some(b)) if a == b || plain => queue!(buf, SetForegroundColor(a), Print('█'), ResetColor)?,
                (Some(a), Some(b)) => queue!(buf, SetForegroundColor(a), SetBackgroundColor(b), Print('▀'), ResetColor)?,
            }
        }
    }
    Ok(())
}

/// Text in one color, bold or not.
type Span = (Color, bool, String);

/// A row on a background that runs the full width.
fn band(buf: &mut Vec<u8>, x: usize, y: usize, width: usize, back: Color, spans: &[Span]) -> io::Result<()> {
    queue!(buf, MoveTo(x as u16, y as u16), SetBackgroundColor(back))?;
    let mut used = 0;
    for (color, _, s) in spans {
        queue!(buf, SetForegroundColor(*color), Print(s))?;
        used += s.width();
    }
    queue!(buf, Print(" ".repeat(width.saturating_sub(used))), ResetColor)
}

/// A count in few characters: 23, 4.7k, 64k, 1.0M.
fn short(n: u64) -> String {
    let (value, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=999_999 => (n as f64 / 1e3, "k"),
        _ => (n as f64 / 1e6, "M"),
    };
    if value < 10.0 { format!("{value:.1}{unit}") } else { format!("{value:.0}{unit}") }
}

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

// Leave out the middle of long code or output. One line is never left out: the
// note that says so takes a line as well.
fn fold(mut lines: Vec<Vec<Span>>, head: usize, tail: usize) -> Vec<Vec<Span>> {
    let hidden = lines.len().saturating_sub(head + tail);
    if hidden > 1 {
        lines.splice(head..head + hidden, [vec![(FAINT, false, format!("… {hidden} more lines    Ctrl+O"))]]);
    }
    lines
}

// The end of a path says more than its start.
fn clip_path(s: &str, width: usize) -> String {
    let s = clean(s).replace('\n', " ");
    if s.width() <= width {
        return s;
    }
    let mut used = 0;
    let end: Vec<char> = s
        .chars()
        .rev()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used < width
        })
        .collect();
    std::iter::once('…').chain(end.into_iter().rev()).collect()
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
    /// What Cody is doing now, and for how long.
    fn activity(&self) -> String {
        if !self.busy || self.pending.is_some() {
            return self.status.clone();
        }
        let time = self.since.elapsed();
        let mark = TURNS[(time.as_millis() / TICK.as_millis()) as usize % TURNS.len()];
        format!("{mark} {} {}", self.status, lasted(time))
    }

    /// Redraw only the line that says so, so that a running task never makes the screen flicker.
    pub(super) fn tick(&self) -> io::Result<()> {
        let (cols, rows) = terminal::size()?;
        let (cols, rows) = (cols as usize, rows as usize);
        if cols < 24 || rows < 10 {
            return Ok(());
        }
        let width = (cols - 4).min(104);
        let mut out = Vec::new();
        queue!(out, BeginSynchronizedUpdate, SavePosition, MoveTo(0, (rows - 3) as u16), Clear(ClearType::CurrentLine))?;
        self.state(&mut out, (cols - width) / 2, rows - 3, width)?;
        queue!(out, RestorePosition, EndSynchronizedUpdate)?;
        let mut stdout = io::stdout().lock();
        stdout.write_all(&out)?;
        stdout.flush()
    }

    /// The folder, what Cody is doing and the keys for it.
    fn state(&self, out: &mut Vec<u8>, left: usize, y: usize, width: usize) -> io::Result<()> {
        let end = left + width;
        let hint = if !self.menu().is_empty() {
            "↑ ↓  Choose    Enter  Accept"
        } else if self.scroll > 0 {
            "PgDn  ↓"
        } else if self.pending.is_some() && self.more {
            "PgUp  Code above    Esc  Cancel"
        } else if self.busy {
            "Esc  Cancel"
        } else {
            "/  Commands"
        };
        let attached = match self.images.len() {
            0 => String::new(),
            1 => "1 image attached".into(),
            n => format!("{n} images attached"),
        };
        let between = if attached.is_empty() || self.status.is_empty() { "" } else { "  ·  " };
        let status = clip(&format!("{attached}{between}{}", self.activity()), width / 2);
        let gap = if status.is_empty() { 0 } else { 4 };
        let hint = if status.width() + gap + hint.width() > width * 2 / 3 { "" } else { hint };
        let right = status.width() + if hint.is_empty() { 0 } else { gap + hint.width() };
        put(out, left, y, FAINT, &clip_path(&self.folder, width.saturating_sub(right + 2)))?;
        put(out, end - right, y, if self.busy { BLUE } else { FAINT }, &status)?;
        put(out, end - hint.width(), y, FAINT, hint)
    }

    pub(super) fn draw(&mut self) -> io::Result<()> {
        let (cols, rows) = terminal::size()?;
        let (cols, rows) = (cols as usize, rows as usize);
        let mut out = Vec::new();
        queue!(out, BeginSynchronizedUpdate, Hide, Clear(ClearType::All))?;
        if cols < 24 || rows < 10 {
            put(&mut out, 0, 0, BLUE, &clip("Resize for Cody", cols.saturating_sub(1)))?;
            queue!(out, EndSynchronizedUpdate)?;
            return io::stdout().write_all(&out);
        }
        let width = (cols - 4).min(104);
        let left = (cols - width) / 2;
        let end = left + width;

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
        let start = if rows > 16 { 1 } else { 0 };
        // The command menu opens under the draft. A long one scrolls and counts its rows.
        let menu = self.menu();
        let pick = self.pick.min(menu.len().saturating_sub(1));
        let room = (rows - height - 6 - start).min(7);
        let shown = if menu.len() <= room { menu.len() } else { room - 1 };
        let below = if menu.len() <= room { shown } else { room };
        let bar = rows - height - 5 - below;
        let visible = bar - start;
        if self.messages.is_empty() && visible >= 8 && width >= 40 {
            let name = [
                "▄▀▀▀         █     ",
                "█    ▄▀▄ ▄▀▀█ █  █",
                "▀▄▄▄ ▀▄▀ ▀▄▄█ ▀▄▄█",
                "                ▄▀",
            ];
            let mark = LOGO[0].len();
            let x = left + (width - mark - 3 - name[0].width()) / 2;
            let y = start + (visible - 6) / 2;
            logo(&mut out, x, y)?;
            for (i, s) in name.iter().enumerate() {
                put(&mut out, x + mark + 3, y + 1 + i, BLUE, s)?;
            }
            let tips = clip(&format!("v{}  ·  / commands  ·  Alt+Enter new line  ·  Ctrl+C quit", env!("CARGO_PKG_VERSION")), width);
            if visible >= 10 {
                put(&mut out, left + (width - tips.width()) / 2, y + 7, FAINT, &tips)?;
            }
        } else {
            // The user's words stand on a band in the terminal's theme. A terminal that
            // does not say its theme gets a band with its own text color.
            let (back, ink) = match self.light {
                Some(true) => (Color::AnsiValue(254), TEXT),
                Some(false) => (Color::AnsiValue(236), TEXT),
                None => (Color::AnsiValue(238), Color::AnsiValue(255)),
            };
            // Without color there is no band, so a mark starts the user's words.
            let plain = Colored::ansi_color_disabled_memoized();
            let mut lines: Vec<(Option<Color>, Vec<Span>)> = Vec::new();
            for (i, (role, text)) in self.messages.iter().rev().enumerate() {
                let text = clean(text);
                lines.push((None, Vec::new()));
                if *role == "You" {
                    let edge = (!plain).then(|| (Some(back), Vec::new()));
                    lines.extend(edge.clone());
                    lines.extend(prose(&text, ink, width - 4).into_iter().enumerate().rev().map(|(i, mut spans)| {
                        spans.insert(0, (ink, false, if plain && i == 0 { "❯ " } else { "  " }.into()));
                        (Some(back), spans)
                    }));
                    lines.extend(edge);
                } else {
                    let accent = match *role {
                        "Python" | "Notice" => GOLD,
                        "Error" => Color::Red,
                        "Result" => FAINT,
                        _ => BLUE,
                    };
                    let color = if *role == "Result" { FAINT } else { TEXT };
                    // Code and its output keep their columns. Everything else wraps at words.
                    let body = match *role {
                        "Cody" => markdown(&text, width - 2),
                        "Python" | "Result" => wrap(&text, width - 2).into_iter().map(|s| vec![(color, false, s)]).collect(),
                        _ => prose(&text, color, width - 2),
                    };
                    // Code under review always shows in full.
                    let review = reviewing && i == 0;
                    self.more = review && body.len() > visible;
                    let body = match *role {
                        "Python" if !review && !self.unfolded => fold(body, 8, 0),
                        // The end of an output has the outcome.
                        "Result" | "Error" if !self.unfolded => fold(body, 2, 6),
                        _ => body,
                    };
                    lines.extend(body.into_iter().rev().map(|mut spans| {
                        spans.insert(0, (TEXT, false, "  ".into()));
                        (None, spans)
                    }));
                    // Cody's replies need no name: they are the plain text between the bands.
                    if *role != "Cody" {
                        lines.push((None, vec![(accent, false, role.to_string())]));
                    }
                }
                if lines.len() >= visible + self.scroll {
                    break;
                }
            }
            self.scroll = self.scroll.min(lines.len().saturating_sub(visible));
            for (i, (back, spans)) in lines.iter().skip(self.scroll).take(visible).rev().enumerate() {
                match back {
                    Some(back) => band(&mut out, left, start + i, width, *back, spans)?,
                    None => row(&mut out, left, start + i, spans)?,
                }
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
        // Two lines at the bottom. The first says where Cody works and what it is doing.
        self.state(&mut out, left, rows - 3, width)?;
        // The second has what the chat has sent and received, its cost when the model
        // has a price, how full the context is before Cody shortens it, and the model.
        let model = clip(&self.model, width / 2);
        let limit = self.args.context_tokens as u64;
        let full = self.usage.context as f64 * 100.0 / limit as f64;
        let full = if full < 10.0 { format!("{full:.1}") } else { format!("{full:.0}") };
        let cost = self.usage.cost.map(|c| format!(" ${c:.3}")).unwrap_or_default();
        let used = format!("↑{} ↓{}{cost} {full}%/{} (auto)", short(self.usage.input), short(self.usage.output), short(limit));
        put(&mut out, left, rows - 2, FAINT, &clip(&used, width - model.width() - 2))?;
        put(&mut out, end - model.width(), rows - 2, FAINT, &model)?;
        if !reviewing {
            queue!(out, MoveTo((left + 2 + cx) as u16, (bar + 1 + cy - offset) as u16), Show)?;
        }
        queue!(out, EndSynchronizedUpdate)?;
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
    fn long_output_folds_and_paths_keep_their_end() {
        let lines = |n: usize| (0..n).map(|i| vec![(TEXT, false, i.to_string())]).collect::<Vec<_>>();
        let text = |lines: Vec<Vec<Span>>| lines.into_iter().map(|l| l[0].2.clone()).collect::<Vec<_>>();
        assert_eq!(text(fold(lines(9), 2, 6)).len(), 9);
        assert_eq!(text(fold(lines(60), 2, 1)), ["0", "1", "… 57 more lines    Ctrl+O", "59"]);
        assert_eq!(text(fold(lines(10), 8, 0)).last().unwrap(), "… 2 more lines    Ctrl+O");
        assert_eq!(clip_path("~/code/shop", 20), "~/code/shop");
        assert_eq!(clip_path("~/code/店/shop", 8), "…店/shop");
        assert_eq!([8, 65, 7805].map(|s| lasted(Duration::from_secs(s))), ["8s", "1m 05s", "2h 10m"]);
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
