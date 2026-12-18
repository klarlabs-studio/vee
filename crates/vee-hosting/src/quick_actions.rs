//! GitLab runs a quick action (`/merge`, `/approve`, `/assign_reviewer …`)
//! written on its own line of a note or description, as the author of the
//! note: for text Vee posts, as Vee. [`inert_quick_actions`] makes every
//! such line show as text instead (ADR 0077).

const ZERO_WIDTH_SPACE: char = '\u{200b}';

/// `text` with a zero-width space before every `/` that starts a line and
/// is followed by a letter, as every quick action's name is, so no line can
/// run one. `//`, `/*` and `/1` are left alone.
///
/// It reads the text more broadly than GitLab does. A line starts after any
/// line break (`\n`, `\r`, NEL, LINE SEPARATOR, PARAGRAPH SEPARATOR) and
/// after leading whitespace, block-quote markers, list and task-list
/// markers. It also applies inside code blocks: GitLab skips those, but
/// where a block ends depends on parsing that a writer of hostile text can
/// make Vee and GitLab disagree on. Nothing is removed, and the text reads
/// the same.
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
            if chars.get(index) == Some(&'/')
                && chars.get(index + 1).is_some_and(char::is_ascii_alphabetic)
            {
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

/// Whether [`inert_quick_actions`] would change `text`: some line of it
/// could run a quick action.
pub fn could_run_quick_action(text: &str) -> bool {
    inert_quick_actions(text) != text
}

/// `text` with a zero-width space before each fence or HTML block opener
/// that is still open where the text ends, so text Vee appends after it,
/// such as a suggestion, starts outside any block. Such an opener could
/// otherwise swallow what follows until something later closes it, and
/// what came after that closer would be read on its own (ADR 0077).
///
/// It reads lines as GitLab does, `\r` deleted, and only top-level ones: a
/// block inside a list item or a block quote ends at the blank line and
/// unindented paragraph that Vee appends anyway. Openers are fences of three
/// or more backticks or tildes, `>>>` quotes, and the HTML blocks that a
/// blank line does not end (`<script`, `<pre`, `<style`, `<textarea`,
/// `<!--`, `<?`, `<!X`, `<![CDATA[`).
pub fn disarm_open_blocks(text: &str) -> String {
    let mut text = text.to_owned();
    // Each pass disarms one opener, and no pass makes a new one.
    while let Some(at) = open_block_opener(&text) {
        text.insert(at, ZERO_WIDTH_SPACE);
    }
    text
}

enum Block {
    None,
    Fence { marker: char, length: usize },
    Html { ends: &'static [&'static str] },
    Quote,
}

/// Where the opener of the top-level block still open at the end of `text`
/// starts, if one is.
fn open_block_opener(text: &str) -> Option<usize> {
    let mut block = Block::None;
    let mut opener = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let line_offset = offset;
        offset += line.len();
        // Up to three spaces may precede an opener or a closer; GitLab
        // deletes every `\r` before it parses.
        let mut spaces = 0;
        let mut start = line.len();
        for (at, character) in line.char_indices() {
            match character {
                ' ' => spaces += 1,
                '\r' => {}
                _ => {
                    start = at;
                    break;
                }
            }
        }
        let rest = line[start..].replace(['\r', '\n'], "");
        let lower = rest.to_ascii_lowercase();
        let top_level = spaces <= 3;
        block = match block {
            Block::None if top_level => {
                let opened = fence_opener(&rest)
                    .or_else(|| html_opener(&lower).filter(|block| !closes(block, &lower)))
                    .or_else(|| (rest.trim_end() == ">>>").then_some(Block::Quote));
                if opened.is_some() {
                    opener = line_offset + start;
                }
                opened.unwrap_or(Block::None)
            }
            Block::Fence { marker, length } if top_level && fence_closes(&rest, marker, length) => {
                Block::None
            }
            Block::Html { ends } if ends.iter().any(|end| lower.contains(end)) => Block::None,
            Block::Quote if top_level && rest.trim_end() == ">>>" => Block::None,
            open => open,
        };
    }
    (!matches!(block, Block::None)).then_some(opener)
}

fn fence_opener(line: &str) -> Option<Block> {
    let marker = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.chars().take_while(|c| *c == marker).count();
    let info = &line[length..];
    (length >= 3 && !(marker == '`' && info.contains('`')))
        .then_some(Block::Fence { marker, length })
}

fn fence_closes(line: &str, marker: char, length: usize) -> bool {
    let run = line.chars().take_while(|c| *c == marker).count();
    run >= length && line[run..].trim_matches([' ', '\t']).is_empty()
}

fn html_opener(lower: &str) -> Option<Block> {
    const RAW: &[&str] = &["</script>", "</pre>", "</style>", "</textarea>"];
    let raw = ["<script", "<pre", "<style", "<textarea"]
        .iter()
        .any(|tag| {
            lower.strip_prefix(tag).is_some_and(|after| {
                after.is_empty() || after.starts_with(|c: char| c == '>' || c.is_ascii_whitespace())
            })
        });
    if raw {
        Some(Block::Html { ends: RAW })
    } else if lower.starts_with("<!--") {
        Some(Block::Html { ends: &["-->"] })
    } else if lower.starts_with("<?") {
        Some(Block::Html { ends: &["?>"] })
    } else if lower.starts_with("<![cdata[") {
        Some(Block::Html { ends: &["]]>"] })
    } else if lower
        .strip_prefix("<!")
        .is_some_and(|after| after.starts_with(|c: char| c.is_ascii_alphabetic()))
    {
        Some(Block::Html { ends: &[">"] })
    } else {
        None
    }
}

/// Whether an HTML block ends on the line that opens it.
fn closes(block: &Block, lower: &str) -> bool {
    match block {
        Block::Html { ends } => ends.iter().any(|end| match *end {
            // `<!-->` and `<!--->` end at once; otherwise the end follows the opener.
            "-->" => lower.contains("-->"),
            ">" => lower[2..].contains('>'),
            end => lower.contains(end),
        }),
        _ => false,
    }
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
            "// a comment",
            "/* a comment */",
            "/1",
            "/",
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
    fn a_block_left_open_is_disarmed_and_a_closed_one_kept() {
        for open in [
            "Finding.\n\n~~~",
            "Finding.\n\n``````",
            "Finding.\n\n```rust\nlet a = 1;",
            "Finding.\n\n   ~~~~\nx\n~~~",
            "Finding.\n\n<pre>",
            "Finding.\n\n<PRE class=\"x\">",
            "Finding.\n\n<script>",
            "Finding.\n\n<style>\nx",
            "Finding.\n\n<textarea",
            "Finding.\n\n<!--",
            "Finding.\n\n<?",
            "Finding.\n\n<!DOCTYPE",
            "Finding.\n\n<![CDATA[",
            "Finding.\n\n>>>\nquoted",
            "Finding.\r\n\r\n\r~~~",
            "```\na\n```\n~~~",
        ] {
            let disarmed = disarm_open_blocks(open);
            assert_eq!(
                open_block_opener(&disarmed),
                None,
                "{open:?} -> {disarmed:?}"
            );
            assert_eq!(disarmed.replace(ZERO_WIDTH_SPACE, ""), open);
            assert_ne!(disarmed, open, "{open:?}");
        }
        for closed in [
            "Finding.",
            "```rust\nlet a = 1;\n```",
            "~~~~\nx\n~~~\n~~~~",
            "<pre>x</pre>",
            "<pre>\nx\n</PRE>",
            "<!-- note -->",
            "<!-->",
            "<!DOCTYPE html>",
            ">>>\nquoted\n>>>",
            "    ~~~",
            "- ~~~",
            "> <pre>",
            "``` a`b",
            "<prefix>",
            "<div>",
        ] {
            assert_eq!(disarm_open_blocks(closed), closed, "{closed:?}");
        }
    }

    #[test]
    fn inert_text_stays_inert() {
        let once = inert_quick_actions("Fine.\n/merge\n> /close");
        assert_eq!(inert_quick_actions(&once), once);
    }
}
