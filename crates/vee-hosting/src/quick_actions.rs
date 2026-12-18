//! GitLab runs a quick action (`/merge`, `/approve`, `/assign_reviewer …`)
//! written on its own line of a note or description, as the author of the
//! note: for text Vee posts, as Vee. [`inert_quick_actions`] makes every
//! such line show as text instead (ADR 0077).

const ZERO_WIDTH_SPACE: char = '\u{200b}';

/// `text` with a zero-width space before every `/` that starts a line,
/// so no line can run a quick action. It reads the text more broadly than
/// GitLab does. A line starts after any line break (`\n`, `\r`, NEL, LINE
/// SEPARATOR, PARAGRAPH SEPARATOR) and after leading whitespace, block-quote
/// markers, list and task-list markers. It also applies inside code blocks:
/// GitLab skips those, but where a block ends depends on parsing that a
/// writer of hostile text can make Vee and GitLab disagree on. Nothing is
/// removed, and the text reads the same.
pub fn inert_quick_actions(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut line_start = true;
    while index < chars.len() {
        if line_start {
            line_start = false;
            let prefix = line_prefix(&chars[index..]);
            out.extend(&chars[index..index + prefix]);
            index += prefix;
            if chars.get(index) == Some(&'/') {
                out.push(ZERO_WIDTH_SPACE);
            }
            continue;
        }
        let character = chars[index];
        out.push(character);
        index += 1;
        line_start = is_line_break(character);
    }
    out
}

fn is_line_break(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_blank(character: char) -> bool {
    character.is_whitespace() && !is_line_break(character)
}

/// How many characters at the start of `line` are whitespace or Markdown
/// container markers: `>`, `-`, `*` or `+` and a task box (`[ ]`, `[x]`)
/// before a space, or an ordered-list number with `.` or `)` before a space.
fn line_prefix(line: &[char]) -> usize {
    let blank_at = |at: usize| line.get(at).copied().is_some_and(is_blank);
    let mut at = 0;
    loop {
        let start = at;
        while blank_at(at) {
            at += 1;
        }
        match line.get(at) {
            Some('>') => at += 1,
            Some('-' | '*' | '+') if blank_at(at + 1) => at += 1,
            Some('[')
                if matches!(line.get(at + 1), Some(' ' | 'x' | 'X'))
                    && line.get(at + 2) == Some(&']')
                    && blank_at(at + 3) =>
            {
                at += 3
            }
            Some(digit) if digit.is_ascii_digit() => {
                let digits = line[at..]
                    .iter()
                    .take_while(|character| character.is_ascii_digit())
                    .count();
                if digits <= 9
                    && matches!(line.get(at + digits), Some('.' | ')'))
                    && blank_at(at + digits + 1)
                {
                    at += digits + 1;
                }
            }
            _ => {}
        }
        if at == start {
            return at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a line of `text`, read as broadly as [`inert_quick_actions`]
    /// reads it, still starts with `/`.
    fn starts_a_line_with_a_slash(text: &str) -> bool {
        text.split(is_line_break).any(|line| {
            let chars: Vec<char> = line.chars().collect();
            chars.get(line_prefix(&chars)) == Some(&'/')
        })
    }

    #[test]
    fn a_slash_starting_a_line_is_inert_however_the_line_starts() {
        for text in [
            "/merge",
            "/MERGE now",
            "Fine.\n/merge",
            "Fine.\r\n/merge",
            "Fine.\r/merge",
            "Fine.\u{85}/merge",
            "Fine.\u{2028}/merge",
            "Fine.\u{2029}/merge",
            "  /merge",
            "\t/merge",
            "\u{a0}/merge",
            "\u{3000}/merge",
            "- /merge",
            "* /merge",
            "+ /merge",
            "- [ ] /merge",
            "- [x] /merge",
            "1. /merge",
            "12) /merge",
            "> /merge",
            ">> /merge",
            "> - > 3. /merge",
            "```\n/merge\n```",
            "    /merge",
            "\n\n/merge\n\n/approve",
        ] {
            let inert = inert_quick_actions(text);
            assert!(!starts_a_line_with_a_slash(&inert), "{text:?} -> {inert:?}");
            assert_eq!(
                inert.replace(ZERO_WIDTH_SPACE, ""),
                text,
                "nothing else changes"
            );
        }
    }

    #[test]
    fn a_slash_inside_a_line_is_left_alone() {
        for text in [
            "path /a/b",
            "a/b",
            "-/merge",
            "1./merge",
            "x",
            "",
            "\n",
            "\u{200b}/merge",
        ] {
            assert_eq!(inert_quick_actions(text), text);
        }
    }

    #[test]
    fn inert_text_stays_inert() {
        let once = inert_quick_actions("Fine.\n/merge\n> /close");
        assert_eq!(inert_quick_actions(&once), once);
    }
}
