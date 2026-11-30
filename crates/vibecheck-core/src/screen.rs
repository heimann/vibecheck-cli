//! How human-facing output is coloured. Every screen is plain text, like
//! the rest of the CLI's output: no banner, no frame. On a colour terminal,
//! a state line (PASSED, FAILED, `[+]`, `[X]` and the rest) gets an
//! ordinary terminal colour; the words are the same either way, so nothing
//! reads as more proven when it is coloured. The shell decides the `Style`;
//! the core never looks at the terminal.

/// How to draw. `Plain` for pipes, files and `NO_COLOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    /// A terminal that shows colour.
    Color,
}

/// What a piece of text means, which decides its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Text,
    Dim,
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
    fn ansi16(self) -> &'static str {
        match self {
            Tone::Text => "39",
            Tone::Dim | Tone::Unproven => "90",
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
    match style {
        // Ordinary text keeps the terminal's own colour.
        Style::Plain => text.to_string(),
        Style::Color if tone == Tone::Text => text.to_string(),
        Style::Color => format!("\x1b[{}m{text}\x1b[0m", tone.ansi16()),
    }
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

/// `text` as one screen, each line coloured by `tone_of`. `Plain` returns
/// `text` unchanged.
pub fn screen(style: Style, text: &str) -> String {
    text.lines()
        .map(|l| format!("{}\n", paint(style, tone_of(l), l)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_is_the_text_and_colour_never_changes_the_words() {
        let text = "vibecheck: FAILED\n  [X] BROKEN  claim a: says\nnot proven:\n  - x\n";
        assert_eq!(screen(Style::Plain, text), text);
        let color = screen(Style::Color, text);
        assert!(color.contains("\x1b[91m  [X] BROKEN"));
        let stripped: String = color
            .replace("\x1b[0m", "")
            .replace("\x1b[91m", "")
            .replace("\x1b[90m", "");
        assert_eq!(stripped, text);
        assert_eq!(screen(Style::Color, "head 1234\n"), "head 1234\n");
        assert_eq!(tone_of("  [o] HOLDS FOR OLD CASES ONLY"), Tone::Weak);
    }
}
