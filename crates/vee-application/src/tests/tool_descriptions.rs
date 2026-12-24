use super::*;

const RECALL_GO: &str = "package main\n\ntype recallOutput struct {\n\tAnswer string `json:\"answer\"`\n\tRelated []string `json:\"related\"`\n}\n\nfunc newRecallOutput(answer string) recallOutput {\n\treturn recallOutput{Answer: answer}\n}\n";

const MCP_GO: &str = "package main\n\nfunc register(srv *Server) {\n\tsrv.Tool(\"recall_at_time\").\n\t\tDescription(\"Answer a question against the knowledge base at a historical instant.\").\n\t\tOutputSchema(recallOutput{}).\n\t\tHandler(runRecallAtTime)\n\n\tsrv.Tool(\"who_knows\").\n\t\tDescription(\"Rank the workers whose memory best matches a topic.\").\n\t\tOutputSchema(whoKnowsOutput{}).\n\t\tHandler(runWhoKnows)\n}\n";

/// The declarations around the changed lines are what the change touches.
#[test]
fn the_declarations_around_changed_lines_are_touched() {
    assert_eq!(
        touched_symbols("cmd/recall.go", RECALL_GO, &[(5, 5)]),
        BTreeSet::from(["recallOutput".to_owned()])
    );
    let python = "def search_notes(store, query):\n    return [n.title for n in store.search(query)]\n\n\ndef read_note(store, note_id):\n    return store.get(note_id)\n";
    assert_eq!(
        touched_symbols("handlers/search.py", python, &[(2, 2)]),
        BTreeSet::from(["search_notes".to_owned()])
    );
}

/// A registration naming a touched type or handler is a description block;
/// one naming none is not, and one on the changed lines is already seen.
#[test]
fn description_blocks_name_a_touched_declaration() {
    let symbols = BTreeSet::from(["recallOutput".to_owned()]);
    let blocks = description_blocks("cmd/mcp.go", MCP_GO, &symbols, &[]);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert!(blocks[0].text.contains("recall_at_time"));
    assert_eq!(blocks[0].names, ["recallOutput"]);
    assert!(description_blocks("cmd/mcp.go", MCP_GO, &symbols, &[(5, 5)]).is_empty());
    let unrelated = BTreeSet::from(["mergeScopes".to_owned()]);
    assert!(description_blocks("cmd/mcp.go", MCP_GO, &unrelated, &[]).is_empty());
    // A whole word only: recallOutputs is another name.
    let longer = BTreeSet::from(["recallOutp".to_owned()]);
    assert!(description_blocks("cmd/mcp.go", MCP_GO, &longer, &[]).is_empty());
}

/// A tool of the same name in another file, as in a Python definitions list.
#[test]
fn a_tool_of_the_same_name_elsewhere_is_a_description_block() {
    let definitions = "TOOLS = [\n    {\n        \"name\": \"search_notes\",\n        \"description\": (\n            \"Returns every matching note's title as a plain string.\"\n        ),\n    },\n]\n";
    let symbols = BTreeSet::from(["search_notes".to_owned()]);
    let blocks = description_blocks("tools/definitions.py", definitions, &symbols, &[]);
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].text.contains("plain string"));
}

/// The blocks sent stay within `MAX_DESCRIPTION_BYTES`.
#[test]
fn description_blocks_are_bounded() {
    let block = |n: usize| DescriptionExcerpt {
        path: format!("f{n}.go"),
        start_line: 1,
        end_line: 1,
        text: "x".repeat(2_000),
        names: vec!["recallOutput".into()],
    };
    let sent = bounded((0..5).map(block).collect());
    assert_eq!(sent.len(), 3);
}

/// A plain word is no touched symbol: it would match the prose of a
/// description rather than its code.
#[test]
fn plain_words_are_not_touched_symbols() {
    let go = "package main\n\nfunc Answer(q string) string {\n\treturn q\n}\n\nfunc recallAnswer(q string) string {\n\treturn q\n}\n";
    assert_eq!(
        touched_symbols("cmd/answer.go", go, &[(4, 4), (8, 8)]),
        BTreeSet::from(["recallAnswer".to_owned()])
    );
}
