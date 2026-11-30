//! The retro look for human-facing output (`docs/retro-style.md`, shared
//! with the web app's `web/src/theme/Retro.ts`, in the server repo): Commodore 64 colours, ASCII
//! boxes. No `READY.` at the end: that is the gate's word for a change that
//! can ship, and a screen saying it after a failed run reads as a pass. The shell decides the `Style`; the core
//! never looks at the terminal.
//!
//! Style only adds colour and a frame. The words are the same in every
//! style, so nothing reads as more proven when it is styled, and plain
//! output (not a terminal, or `--json`) is the text alone.

/// How to draw. `Plain` for pipes and files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    /// A terminal with `NO_COLOR` set: frames, no colour.
    Mono,
    /// A terminal with 16 colours.
    Ansi16,
    /// A terminal with 24-bit colour (`COLORTERM=truecolor`).
    TrueColor,
}

/// What a piece of text means, which decides its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Text,
    Dim,
    Frame,
    Holds,
    Weak,
    Broken,
    Stale,
    Unproven,
    Blocked,
    Retired,
    CantTell,
    Trust,
}

impl Tone {
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            // Never painted in the CLI (`paint` gives ordinary text the
            // terminal's default foreground); the web's text colour.
            Tone::Text => (0xe6, 0xe1, 0xff),
            Tone::Dim | Tone::Retired => (0x78, 0x69, 0xc4),
            Tone::Frame => (0x40, 0x31, 0x8d),
            Tone::Holds => (0x9a, 0xe2, 0x9b),
            Tone::Weak => (0xed, 0xe1, 0x71),
            Tone::Broken | Tone::CantTell => (0xcb, 0x7e, 0x75),
            Tone::Stale => (0xc7, 0x9a, 0x59),
            Tone::Unproven => (0x9d, 0x9d, 0x9d),
            Tone::Blocked => (0xb6, 0x7d, 0xc0),
            Tone::Trust => (0x6a, 0xbf, 0xc6),
        }
    }

    fn ansi16(self) -> &'static str {
        match self {
            Tone::Text => "39",
            Tone::Dim | Tone::Unproven => "90",
            Tone::Frame => "34",
            Tone::Holds => "92",
            Tone::Weak => "93",
            Tone::Broken => "91",
            Tone::Stale => "33",
            Tone::Blocked => "95",
            Tone::Retired => "2",
            Tone::CantTell => "1;91",
            Tone::Trust => "96",
        }
    }
}

pub fn paint(style: Style, tone: Tone, text: &str) -> String {
    let bold = if tone == Tone::CantTell { "1;" } else { "" };
    match style {
        Style::Plain | Style::Mono => text.to_string(),
        // Ordinary text keeps the terminal's own foreground, so it reads on
        // light and dark themes alike; only meaningful tones get a colour.
        Style::Ansi16 => format!("\x1b[{}m{text}\x1b[0m", tone.ansi16()),
        Style::TrueColor if tone == Tone::Text => format!("\x1b[39m{text}\x1b[0m"),
        Style::TrueColor => {
            let (r, g, b) = tone.rgb();
            format!("\x1b[{bold}38;2;{r};{g};{b}m{text}\x1b[0m")
        }
    }
}

/// The widest a box gets; longer lines wrap inside it.
const MAX_WIDTH: usize = 96;

/// Splits a line into pieces of at most `width` characters, continuing
/// with the line's own indent plus two spaces.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= width {
        return vec![line.to_string()];
    }
    let indent = chars
        .iter()
        .take_while(|c| **c == ' ')
        .count()
        .min(width / 2)
        + 2;
    let mut out = Vec::new();
    let mut at = 0;
    let mut room = width;
    while at < chars.len() {
        let mut end = (at + room).min(chars.len());
        // Break after the last space that fits, unless the piece has none.
        if end < chars.len() {
            if let Some(sp) = chars[at..end].iter().rposition(|c| *c == ' ') {
                if sp > 0 {
                    end = at + sp + 1;
                }
            }
        }
        let piece: String = chars[at..end].iter().collect();
        let lead = if out.is_empty() {
            String::new()
        } else {
            " ".repeat(indent)
        };
        out.push(format!("{lead}{}", piece.trim_end()));
        at = end;
        room = width - indent;
    }
    out
}

/// The tone of one line of a summary, from the words it starts with.
pub fn tone_of(line: &str) -> Tone {
    let t = line.trim_start();
    let starts = |p: &str| t.starts_with(p);
    if starts("vibecheck: PASSED") && t.contains("old cases") {
        Tone::Weak
    } else if starts("[+]") || starts("vibecheck: PASSED, change shown") {
        Tone::Holds
    } else if starts("[X]") || starts("vibecheck: FAILED") {
        Tone::Broken
    } else if starts("[o]") || starts("[!]") || starts("vibecheck: PASSED, no new claim") {
        Tone::Weak
    } else if starts("[?]") {
        Tone::CantTell
    } else if starts("[~]") {
        Tone::Weak
    } else if starts("[ ]") {
        Tone::Unproven
    } else if starts("[-]") {
        Tone::Dim
    } else if starts("vibecheck: PASSED") {
        Tone::Unproven
    } else if starts("not proven") || starts("- ") || starts("signature:") {
        Tone::Dim
    } else {
        Tone::Text
    }
}

/// `text` framed as one screen with `title`, each line coloured by
/// `tone_of`. `Plain` returns `text` unchanged.
pub fn screen(style: Style, title: &str, text: &str) -> String {
    if style == Style::Plain {
        return text.to_string();
    }
    // Wrapped pieces keep the colour of the line they came from.
    let lines: Vec<(Tone, String)> = text
        .lines()
        .flat_map(|l| {
            let tone = tone_of(l);
            wrap(l, MAX_WIDTH).into_iter().map(move |p| (tone, p))
        })
        .collect();
    let width = lines
        .iter()
        .map(|(_, l)| l.chars().count())
        .max()
        .unwrap_or(0)
        .max(title.chars().count() + 6);
    let frame = |s: &str| paint(style, Tone::Frame, s);
    let label = format!("-[ {title} ]");
    let rest = (width + 2).saturating_sub(label.chars().count());
    let mut out = frame(&format!("+{label}{}+", "-".repeat(rest)));
    out.push('\n');
    for (tone, l) in &lines {
        let pad = width - l.chars().count();
        out.push_str(&format!(
            "{} {}{} {}\n",
            frame("|"),
            paint(style, *tone, l),
            " ".repeat(pad),
            frame("|")
        ));
    }
    out.push_str(&frame(&format!("+{}+", "-".repeat(width + 2))));
    out.push('\n');
    out
}

/// The two-line start-up flourish, for stderr; nothing when `Plain`.
pub fn banner(style: Style, version: &str) -> Vec<String> {
    if style == Style::Plain {
        return Vec::new();
    }
    vec![
        paint(
            style,
            Tone::Frame,
            &format!("**** VIBECHECK {version} ****"),
        ),
        paint(style, Tone::Dim, "EVIDENCE OR IT DIDN'T HAPPEN. LOADING..."),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_is_the_text_and_styles_never_change_the_words() {
        let text = "vibecheck: FAIL\n  [X] BROKEN  claim a: says\nnot proven:\n  - x\n";
        assert_eq!(screen(Style::Plain, "VIBECHECK", text), text);
        let mono = screen(Style::Mono, "VIBECHECK", text);
        assert!(!mono.contains('\x1b'));
        for l in text.lines() {
            assert!(mono.contains(l), "{l}");
        }
        assert!(mono.ends_with("+\n"));
        let rows: Vec<usize> = mono
            .lines()
            .filter(|l| l.starts_with(['|', '+']))
            .map(|l| l.chars().count())
            .collect();
        assert!(
            rows.windows(2).all(|w| w[0] == w[1]),
            "box edges line up: {rows:?}"
        );
        let color = screen(Style::TrueColor, "VIBECHECK", text);
        assert!(color.contains("38;2;203;126;117m  [X] BROKEN"));
        // Ordinary lines use the terminal's default foreground, never the
        // web's near-white, which vanishes on a light theme.
        let ordinary = screen(Style::TrueColor, "T", "head 1234 (tree 5678)\n");
        assert!(ordinary.contains("\x1b[39mhead 1234"), "{ordinary:?}");
        assert!(!ordinary.contains("38;2;230;225;255"), "{ordinary:?}");
        assert_eq!(tone_of("  [o] HOLDS FOR OLD CASES ONLY"), Tone::Weak);
    }

    #[test]
    fn long_lines_wrap_inside_the_box() {
        let long = format!("  {}", "x".repeat(250));
        let out = screen(Style::Mono, "T", &long);
        assert!(out.lines().all(|l| l.chars().count() <= MAX_WIDTH + 4));
        assert_eq!(out.matches('x').count(), 250);
        let words = screen(
            Style::Mono,
            "T",
            &format!("{} differ from CI", "word ".repeat(19)),
        );
        assert!(
            words.contains("| from CI")
                || words.contains("  from CI")
                || words.contains("differ from CI"),
            "{words}"
        );
        assert!(!words.contains("f\n"), "breaks between words: {words}");
    }
}
