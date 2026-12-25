//! What the rules of a script read of a note, and the check of their queries.

use rnote_client::script::{ExtError, ProposedFile, RuleList};
use rnote_core::{
    FileKind, PropNode, PropScalar, PropValue, QueryNote, parse_front_matter, parse_query_spec,
};
use serde_json::Value as JsonValue;

/// A file as a rule sees it.
pub(super) struct RuleNote {
    pub(super) row: QueryNote,
    pub(super) shown: JsonValue,
}

impl RuleNote {
    pub(super) fn new(file: &ProposedFile) -> Self {
        let kind = FileKind::of(&file.path);
        let text = file.text.as_deref();
        let is_note = kind == FileKind::Note;
        let row = match text.filter(|_| is_note) {
            Some(text) => QueryNote::read(&file.path, text),
            None => QueryNote::named(&file.path),
        };
        let props = text.filter(|_| is_note).map(parse_front_matter);
        let props: serde_json::Map<String, JsonValue> = props
            .into_iter()
            .flatten()
            .map(|p| (p.key, prop_json(p.value)))
            .collect();
        let shown = serde_json::json!({
            "path": row.path,
            "title": row.title,
            "type": kind.as_str(),
            "props": props,
            "tags": row.tags,
            "text": text.unwrap_or_default(),
        });
        Self { row, shown }
    }
}

fn prop_json(value: PropValue) -> JsonValue {
    match value {
        PropValue::Text(text) => text.into(),
        PropValue::Number(text) => match serde_json::from_str::<serde_json::Number>(&text) {
            Ok(number) => number.into(),
            Err(_) => text.into(),
        },
        PropValue::Bool(on) => on.into(),
        PropValue::List(items) => items.into(),
        PropValue::Null => JsonValue::Null,
    }
}

pub(super) fn prop_node(value: JsonValue) -> PropNode {
    PropNode::Scalar(match value {
        JsonValue::Null => PropScalar::Null,
        JsonValue::Bool(on) => PropScalar::Bool(on),
        JsonValue::Number(n) => PropScalar::Number(n.to_string()),
        JsonValue::String(text) => PropScalar::Text(text),
        JsonValue::Array(items) => {
            return PropNode::List(items.into_iter().map(prop_node).collect());
        }
        JsonValue::Object(map) => {
            let entries = map.into_iter().map(|(k, v)| (k, prop_node(v)));
            return PropNode::Map(entries.collect());
        }
    })
}

/// The numbers of the `queries` for which `test` holds.
pub(super) fn matching(queries: &[String], test: impl Fn(&String) -> bool) -> Vec<usize> {
    let all = queries.iter().enumerate();
    all.filter(|(_, query)| test(query))
        .map(|(n, _)| n)
        .collect()
}

/// A rule whose query has no filter would match everything, so it must be an error.
pub(super) fn check_rules(rules: &RuleList) -> Result<(), ExtError> {
    let allows = rules.allows.iter().map(|rule| &rule.query);
    let all = allows.chain(&rules.checks).chain(&rules.guards);
    for query in all.chain(&rules.stamps) {
        if parse_query_spec(query).filters.is_empty() {
            return Err(ExtError::Output(format!(
                "\"{query}\" is not a query, such as \"path:Inbox/\", \"tag:paper\" or \"type:any\""
            )));
        }
    }
    for query in &rules.checks {
        if parse_query_spec(query).names_kind() {
            return Err(ExtError::Output(format!(
                "\"{query}\" has a type, and check takes notes only: leave the type out, or use guard for files"
            )));
        }
    }
    for query in &rules.stamps {
        if parse_query_spec(query).never_takes(FileKind::Note) {
            return Err(ExtError::Output(format!(
                "\"{query}\" matches no note, and stamp takes notes only"
            )));
        }
    }
    Ok(())
}
