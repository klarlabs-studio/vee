//! A test model of how GitLab finds quick actions in a note, ported from
//! `lib/gitlab/quick_actions/extractor.rb` and
//! `lib/banzai/filter/quick_action_filter.rb`. GitLab deletes `\r`, parses
//! the note as GitLab Flavored Markdown (comrak), and searches only the raw
//! lines of top-level paragraphs whose text starts with `/`. A line runs when
//! it is `/<name>`, optionally followed by a space and arguments.
//!
//! It is broader than GitLab in two ways, both of which find more commands:
//! any `/<letters>` counts as a command name, and inline code spans are not
//! excluded.

use comrak::nodes::NodeValue;
use comrak::{parse_document, Arena, Options};

fn options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    options.extension.multiline_block_quotes = true;
    options
}

/// The text of a node as GitLab's filter reads it (Nokogiri `content`).
fn content<'a>(node: comrak::Node<'a>) -> String {
    node.descendants()
        .map(|node| match &node.data().value {
            NodeValue::Text(text) => text.to_string(),
            NodeValue::Code(code) => code.literal.clone(),
            NodeValue::HtmlInline(html) => html.clone(),
            NodeValue::SoftBreak | NodeValue::LineBreak => "\n".into(),
            _ => String::new(),
        })
        .collect()
}

/// The command a raw line runs, if any.
fn command(line: &str) -> Option<String> {
    let rest = line.strip_prefix('/')?;
    let name_length = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let (name, after) = rest.split_at(name_length);
    let starts_with_letter = name.starts_with(|c: char| c.is_ascii_alphabetic());
    (starts_with_letter && (after.is_empty() || after.starts_with(' ') || after.trim().is_empty()))
        .then(|| name.to_ascii_lowercase())
}

/// The quick actions GitLab would run for `note`.
pub(crate) fn quick_actions(note: &str) -> Vec<String> {
    let note = note.replace('\r', "");
    let lines: Vec<&str> = note.split('\n').collect();
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, &note, &options);
    let mut commands = Vec::new();
    for node in root.children() {
        if !matches!(node.data().value, NodeValue::Paragraph) || !content(node).starts_with('/') {
            continue;
        }
        let position = node.data().sourcepos;
        for line in &lines[position.start.line - 1..position.end.line.min(lines.len())] {
            commands.extend(command(line));
        }
    }
    commands
}

/// Whether `note` shows a top-level suggestion block, as GitLab renders one.
pub(crate) fn shows_suggestion(note: &str) -> bool {
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, &note.replace('\r', ""), &options);
    root.children().any(|node| {
        matches!(&node.data().value, NodeValue::CodeBlock(block)
            if block.fenced && block.info.starts_with("suggestion"))
    })
}

#[test]
fn the_model_finds_what_gitlab_runs_and_nothing_it_skips() {
    assert_eq!(quick_actions("/approve"), ["approve"]);
    assert_eq!(
        quick_actions("Fine.\r\n\r\n/merge now\n/LABEL ~x"),
        ["merge", "label"]
    );
    assert_eq!(quick_actions("/x\n/approve"), ["x", "approve"]);
    for skipped in [
        "Fine.\n/approve",
        "- /approve",
        "> /approve",
        "```\n/approve\n```",
        "    /approve",
        "<pre>\n/approve\n</pre>",
        ">>>\n/approve\n>>>",
        "/usr/bin/true",
        "//approve",
        "\u{200b}/approve",
        "&#47;approve",
    ] {
        assert_eq!(quick_actions(skipped), Vec::<String>::new(), "{skipped:?}");
    }
}
