//! Full-tree YAML front matter model, emitter, and path-based editor.

use std::borrow::Cow;
use std::fmt::Write;

use saphyr::{Scalar, Yaml};

use crate::parse::{extract_front_matter, load_yaml};

/// Typed scalar value inside a front matter property tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropScalar {
    Text(String),
    Number(String),
    Bool(bool),
    Null,
}

impl PropScalar {
    /// The value without quotes; nothing for `Null`.
    pub fn to_text(&self) -> String {
        match self {
            PropScalar::Text(s) | PropScalar::Number(s) => s.clone(),
            PropScalar::Bool(b) => b.to_string(),
            PropScalar::Null => String::new(),
        }
    }
}

/// Recursive front matter value node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropNode {
    Scalar(PropScalar),
    List(Vec<PropNode>),
    Map(Vec<(String, PropNode)>),
}

/// One step in a path into a front matter tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PropStep {
    Key(String),
    Index(usize),
}

/// Parses the leading YAML front matter mapping into a full recursive tree,
/// preserving key order. Returns an empty vec when front matter is missing,
/// invalid YAML, or not a mapping.
pub fn parse_front_matter_tree(text: &str) -> Vec<(String, PropNode)> {
    try_front_matter_tree(text).unwrap_or_default()
}

/// Reads properties or returns the reason the raw YAML must stay visible.
pub fn try_front_matter_tree(text: &str) -> Result<Vec<(String, PropNode)>, &'static str> {
    let Some((body, _)) = extract_front_matter(text) else {
        return Ok(Vec::new());
    };
    Ok(load_yaml(body)?
        .first()
        .map(yaml_to_prop_map)
        .unwrap_or_default())
}

/// Converts raw user text into a typed [`PropScalar`]: empty -> `Null`,
/// `"true"`/`"false"` -> `Bool`, plain integer or finite float -> `Number`,
/// everything else (including ISO dates like `2026-12-16`) -> `Text`.
pub fn scalar_from_input(raw: &str) -> PropScalar {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PropScalar::Null;
    }
    if trimmed == "true" {
        return PropScalar::Bool(true);
    }
    if trimmed == "false" {
        return PropScalar::Bool(false);
    }
    if is_plain_number(trimmed) {
        return PropScalar::Number(trimmed.to_string());
    }
    PropScalar::Text(trimmed.to_string())
}

/// Sets or inserts the node at `path`. When the note has no front matter and
/// `path` is `[PropStep::Key(k)]`, prepends a new front matter block.
pub fn set_prop_at(text: &str, path: &[PropStep], value: PropNode) -> String {
    value
        .try_set_at(text, path)
        .unwrap_or_else(|_| text.to_string())
}

impl PropNode {
    /// Sets this value at `path`, reporting an unsafe edit even when the text would not change.
    pub fn try_set_at(self, text: &str, path: &[PropStep]) -> Result<String, &'static str> {
        let refusal = "Cannot edit the front matter of this note";
        let Some(PropStep::Key(root_key)) = path.first() else {
            return Err(refusal);
        };
        let mut doc = match FrontMatterDoc::open(text) {
            OpenFrontMatter::Editable(doc) => doc,
            OpenFrontMatter::Missing if path.len() == 1 && is_valid_key(root_key) => {
                let result = prepend_front_matter(text, &[(root_key.clone(), self)]);
                try_front_matter_tree(&result)?;
                return Ok(result);
            }
            OpenFrontMatter::Uneditable(reason) => return Err(reason),
            _ => return Err(refusal),
        };
        if !set_in_map(&mut doc.entries, path, self) {
            return Err(refusal);
        }
        doc.render_spliced(root_key)
    }
}

/// Sets each property of `props`, or takes it out for `None`. Fails when the front matter
/// cannot take one.
pub fn set_props(text: &str, mut props: Vec<(String, Option<PropNode>)>) -> Result<String, String> {
    props.sort_by_key(|(_, value)| value.is_none());
    let mut text = text.to_string();
    for (key, value) in props {
        let now = try_front_matter_tree(&text)?;
        let now = now.into_iter().find(|(k, _)| *k == key).map(|(_, v)| v);
        if now == value {
            continue;
        }
        let path = [PropStep::Key(key.clone())];
        let new = match value {
            Some(value) => set_prop_at(&text, &path, value),
            None => remove_prop_at(&text, &path)?,
        };
        if new == text {
            return Err(format!("the front matter cannot take \"{key}\""));
        }
        text = new;
    }
    Ok(text)
}

/// Removes the key or list item at `path`. Drops the `---` block when the
/// root mapping becomes empty unless that would hide part of the note.
pub fn remove_prop_at(text: &str, path: &[PropStep]) -> Result<String, &'static str> {
    let Some(PropStep::Key(root_key)) = path.first() else {
        return Ok(text.to_string());
    };
    let mut doc = match FrontMatterDoc::open(text) {
        OpenFrontMatter::Editable(doc) => doc,
        OpenFrontMatter::Uneditable(reason) => return Err(reason),
        OpenFrontMatter::Missing => return Ok(text.to_string()),
    };
    if !remove_in_map(&mut doc.entries, path) {
        return Ok(text.to_string());
    }
    if doc.entries.is_empty() && extract_front_matter(doc.rest).is_some() {
        return Err(
            "Cannot remove the last property. The text below it would become front matter.",
        );
    }
    doc.render_spliced(root_key)
}

/// Appends `item` to the [`PropNode::List`] at `path`.
pub fn push_list_item(text: &str, path: &[PropStep], item: PropNode) -> String {
    let Some(PropStep::Key(root_key)) = path.first() else {
        return text.to_string();
    };
    let OpenFrontMatter::Editable(mut doc) = FrontMatterDoc::open(text) else {
        return text.to_string();
    };
    let Some(PropNode::List(items)) = lookup_mut_in_map(&mut doc.entries, path) else {
        return text.to_string();
    };
    items.push(item);
    doc.render_spliced(root_key)
        .unwrap_or_else(|_| text.to_string())
}

/// Adds `(key, value)` inside the [`PropNode::Map`] at `path` (or the root front
/// matter map when `path` is empty, creating front matter if the note has none).
/// Returns `text` unchanged when `key` already exists in the target map or is invalid.
pub fn add_map_entry(text: &str, path: &[PropStep], key: &str, value: PropNode) -> String {
    if !is_valid_key(key) {
        return text.to_string();
    }
    let mut doc = match FrontMatterDoc::open(text) {
        OpenFrontMatter::Editable(doc) => doc,
        OpenFrontMatter::Missing => {
            if path.is_empty() {
                return set_prop_at(text, &[PropStep::Key(key.to_string())], value);
            }
            return text.to_string();
        }
        OpenFrontMatter::Uneditable(_) => return text.to_string(),
    };
    let target = if path.is_empty() {
        &mut doc.entries
    } else if let Some(PropNode::Map(entries)) = lookup_mut_in_map(&mut doc.entries, path) {
        entries
    } else {
        return text.to_string();
    };
    if target.iter().any(|(k, _)| k == key) {
        return text.to_string();
    }
    target.push((key.to_string(), value));
    let root_key = match path.first() {
        Some(PropStep::Key(k)) => k.as_str(),
        _ => key,
    };
    doc.render_spliced(root_key)
        .unwrap_or_else(|_| text.to_string())
}

/// Emits a root mapping as idiomatic YAML lines terminated by `\n` (empty string
/// when `entries` is empty).
pub fn emit_yaml_map(entries: &[(String, PropNode)]) -> String {
    emit_yaml_map_nl(entries, "\n")
}

fn is_valid_key(key: &str) -> bool {
    !key.trim().is_empty() && !key.contains(['\n', '\r'])
}

fn is_plain_number(s: &str) -> bool {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if unsigned.is_empty() {
        return false;
    }
    let (mantissa, exp) = match unsigned.find(['e', 'E']) {
        Some(idx) => (&unsigned[..idx], Some(&unsigned[idx + 1..])),
        None => (unsigned, None),
    };
    if let Some(exp) = exp {
        let exp_digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    let mantissa_ok = match mantissa.split_once('.') {
        Some((int_part, frac_part)) => {
            (!int_part.is_empty() || !frac_part.is_empty())
                && int_part.bytes().all(|b| b.is_ascii_digit())
                && frac_part.bytes().all(|b| b.is_ascii_digit())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    if !mantissa_ok {
        return false;
    }
    s.parse::<i64>().is_ok() || s.parse::<f64>().is_ok_and(f64::is_finite)
}

fn yaml_to_prop_map(doc: &Yaml) -> Vec<(String, PropNode)> {
    let Some(map) = doc.as_mapping() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(map.len());
    for (k, v) in map {
        let Some(key) = yaml_key_string(k) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        out.push((key, yaml_to_prop_node(v)));
    }
    out
}

fn yaml_key_string(v: &Yaml) -> Option<String> {
    if let Some(s) = v.as_str() {
        Some(s.to_string())
    } else if let Some(i) = v.as_integer() {
        Some(i.to_string())
    } else if let Some(f) = v.as_floating_point() {
        Some(format_float(f))
    } else if let Some(b) = v.as_bool() {
        Some(if b { "true" } else { "false" }.to_string())
    } else if let Yaml::Tagged(_, inner) = v {
        yaml_key_string(inner)
    } else {
        None
    }
}

fn yaml_to_prop_node(v: &Yaml) -> PropNode {
    if v.is_null() {
        PropNode::Scalar(PropScalar::Null)
    } else if let Some(b) = v.as_bool() {
        PropNode::Scalar(PropScalar::Bool(b))
    } else if let Some(i) = v.as_integer() {
        PropNode::Scalar(PropScalar::Number(i.to_string()))
    } else if let Some(f) = v.as_floating_point() {
        PropNode::Scalar(PropScalar::Number(format_float(f)))
    } else if let Some(s) = v.as_str() {
        PropNode::Scalar(PropScalar::Text(s.to_string()))
    } else if let Some(seq) = v.as_vec() {
        PropNode::List(seq.iter().map(yaml_to_prop_node).collect())
    } else if v.as_mapping().is_some() {
        PropNode::Map(yaml_to_prop_map(v))
    } else if let Yaml::Tagged(_, inner) = v {
        yaml_to_prop_node(inner)
    } else {
        PropNode::Scalar(PropScalar::Null)
    }
}

fn format_float(f: f64) -> String {
    if f.is_nan() {
        ".nan".to_string()
    } else if f.is_infinite() {
        if f.is_sign_negative() {
            "-.inf".to_string()
        } else {
            ".inf".to_string()
        }
    } else {
        let s = f.to_string();
        if !s.contains(['.', 'e', 'E']) {
            format!("{s}.0")
        } else {
            s
        }
    }
}

enum OpenFrontMatter<'a> {
    Missing,
    Uneditable(&'static str),
    Editable(FrontMatterDoc<'a>),
}

struct FrontMatterDoc<'a> {
    has_bom: bool,
    nl: &'static str,
    closing_nl: &'static str,
    body: &'a str,
    rest: &'a str,
    entries: Vec<(String, PropNode)>,
}

impl<'a> FrontMatterDoc<'a> {
    fn open(text: &'a str) -> OpenFrontMatter<'a> {
        let Some((body, rest)) = extract_front_matter(text) else {
            return OpenFrontMatter::Missing;
        };
        let entries = match load_editable_map(body) {
            Ok(entries) => entries,
            Err(reason) => return OpenFrontMatter::Uneditable(reason),
        };
        let has_bom = text.starts_with('\u{feff}');
        let s = text.strip_prefix('\u{feff}').unwrap_or(text);
        let nl = match s.find('\n') {
            Some(end) if s[..end].ends_with('\r') => "\r\n",
            _ => "\n",
        };
        let closing_nl = if rest.is_empty() && !text.ends_with('\n') {
            ""
        } else {
            nl
        };
        OpenFrontMatter::Editable(Self {
            has_bom,
            nl,
            closing_nl,
            body,
            rest,
            entries,
        })
    }

    fn render_spliced(self, root_key: &str) -> Result<String, &'static str> {
        let bom = if self.has_bom { "\u{feff}" } else { "" };
        if self.entries.is_empty() {
            return Ok(format!("{bom}{}", self.rest));
        }
        let valid = |body: &String| {
            load_editable_map(body).is_ok_and(|after| {
                after.len() == self.entries.len()
                    && after
                        .iter()
                        .zip(&self.entries)
                        .all(|((key, value), (want, node))| {
                            key == want && (key == root_key || value == node)
                        })
            })
        };
        let body = self
            .splice(root_key)
            .filter(valid)
            .or_else(|| Some(emit_yaml_map_nl(&self.entries, self.nl)).filter(valid));
        let body = body.ok_or("Cannot edit this property without changing other properties.")?;
        Ok(format!(
            "{bom}---{}{body}---{}{}",
            self.nl, self.closing_nl, self.rest
        ))
    }

    fn splice(&self, root_key: &str) -> Option<String> {
        if self.body.trim_start().starts_with('{') {
            return None;
        }
        let spans = top_level_entry_spans(self.body);
        let found = spans.iter().find(|(k, _)| k == root_key);
        let updated = self.entries.iter().find(|(k, _)| k == root_key);

        let new_body = match (found, updated) {
            (Some((_, span)), Some((_, val))) => {
                let mut emitted = emit_yaml_map_nl(&[(root_key.to_string(), val.clone())], self.nl);
                if let Some(comment) = first_line_comment(&self.body[span.clone()])
                    && let Some(end) = emitted.find(self.nl)
                {
                    emitted.insert_str(end, &format!(" {comment}"));
                }
                format!(
                    "{}{}{}",
                    &self.body[..span.start],
                    emitted,
                    &self.body[span.end..]
                )
            }
            (Some((_, span)), None) => {
                format!("{}{}", &self.body[..span.start], &self.body[span.end..])
            }
            (None, Some((_, val))) => {
                let emitted = emit_yaml_map_nl(&[(root_key.to_string(), val.clone())], self.nl);
                let mut out = String::with_capacity(self.body.len() + emitted.len() + 2);
                out.push_str(self.body);
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push_str(self.nl);
                }
                out.push_str(&emitted);
                out
            }
            (None, None) => return None,
        };
        Some(new_body)
    }
}

/// The `# comment` after the value on the first line of an entry.
fn first_line_comment(entry: &str) -> Option<&str> {
    let line = entry.lines().next()?;
    // A `#` inside quotes leaves text before it that does not parse.
    line.match_indices([' ', '\t'])
        .map(|(i, _)| line.split_at(i + 1))
        .filter(|(_, rest)| rest.starts_with('#'))
        .take(64)
        .find(|(before, _)| load_yaml(before).is_ok())
        .map(|(_, comment)| comment.trim_end())
}

fn top_level_entry_spans(body: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let mut starts: Vec<(String, usize)> = Vec::new();
    let mut pos = 0;
    for seg in body.split_inclusive('\n') {
        let line = seg.trim_end_matches(['\r', '\n']);
        if !line.is_empty()
            && !line.starts_with([' ', '\t', '#'])
            && line != "-"
            && !line.starts_with("- ")
            && let Some((raw_k, _)) = crate::task::split_kv_colon(line)
        {
            let key = crate::task::unquote_yaml_key(raw_k);
            if !key.is_empty() {
                starts.push((key, pos));
            }
        }
        pos += seg.len();
    }
    let mut spans = Vec::with_capacity(starts.len());
    for i in 0..starts.len() {
        let start = starts[i].1;
        let raw_end = starts.get(i + 1).map_or(body.len(), |(_, next)| *next);
        let mut end = start;
        let mut cur = start;
        for seg in body[start..raw_end].split_inclusive('\n') {
            cur += seg.len();
            let trimmed = seg.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                end = cur;
            }
        }
        spans.push((starts[i].0.clone(), start..end));
    }
    spans
}

pub(crate) fn load_editable_map(body: &str) -> Result<Vec<(String, PropNode)>, &'static str> {
    let refusal = "Cannot edit the front matter of this note";
    let docs = load_yaml(body)?;
    let Some(doc) = docs.first() else {
        return Ok(Vec::new());
    };
    if doc.is_null() {
        return Ok(Vec::new());
    }
    let map = doc.as_mapping().ok_or(refusal)?;
    if map
        .keys()
        .any(|k| yaml_key_string(k).is_none_or(|s| s.is_empty()))
    {
        return Err(refusal);
    }
    Ok(yaml_to_prop_map(doc))
}

pub(crate) fn prepend_front_matter(text: &str, entries: &[(String, PropNode)]) -> String {
    let has_bom = text.starts_with('\u{feff}');
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let nl = if s.contains("\r\n") { "\r\n" } else { "\n" };
    let bom = if has_bom { "\u{feff}" } else { "" };
    let yaml = emit_yaml_map_nl(entries, nl);
    format!("{bom}---{nl}{yaml}---{nl}{s}")
}

fn upsert_map_entry(entries: &mut Vec<(String, PropNode)>, key: &str, value: PropNode) {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
        *existing = value;
    } else {
        entries.push((key.to_string(), value));
    }
}

fn lookup_mut<'a>(mut node: &'a mut PropNode, path: &[PropStep]) -> Option<&'a mut PropNode> {
    for step in path {
        node = match (node, step) {
            (PropNode::Map(entries), PropStep::Key(k)) => {
                entries.iter_mut().find(|(ek, _)| ek == k).map(|(_, v)| v)?
            }
            (PropNode::List(items), PropStep::Index(i)) => items.get_mut(*i)?,
            _ => return None,
        };
    }
    Some(node)
}

fn lookup_mut_in_map<'a>(
    entries: &'a mut [(String, PropNode)],
    path: &[PropStep],
) -> Option<&'a mut PropNode> {
    let (first, rest) = path.split_first()?;
    let PropStep::Key(k) = first else {
        return None;
    };
    let head = entries.iter_mut().find(|(ek, _)| ek == k).map(|(_, v)| v)?;
    lookup_mut(head, rest)
}

fn set_in_map(entries: &mut Vec<(String, PropNode)>, path: &[PropStep], value: PropNode) -> bool {
    let Some((last, prefix)) = path.split_last() else {
        return false;
    };
    if prefix.is_empty() {
        let PropStep::Key(k) = last else {
            return false;
        };
        if !is_valid_key(k) {
            return false;
        }
        upsert_map_entry(entries, k, value);
        return true;
    }
    let Some(parent) = lookup_mut_in_map(entries, prefix) else {
        return false;
    };
    match (parent, last) {
        (PropNode::Map(map), PropStep::Key(k)) if is_valid_key(k) => {
            upsert_map_entry(map, k, value);
            true
        }
        (PropNode::List(list), PropStep::Index(i)) if *i < list.len() => {
            list[*i] = value;
            true
        }
        _ => false,
    }
}

fn remove_in_map(entries: &mut Vec<(String, PropNode)>, path: &[PropStep]) -> bool {
    let Some((last, prefix)) = path.split_last() else {
        return false;
    };
    if prefix.is_empty() {
        let PropStep::Key(k) = last else {
            return false;
        };
        if let Some(pos) = entries.iter().position(|(ek, _)| ek == k) {
            entries.remove(pos);
            return true;
        }
        return false;
    }
    let Some(parent) = lookup_mut_in_map(entries, prefix) else {
        return false;
    };
    match (parent, last) {
        (PropNode::Map(map), PropStep::Key(k)) => {
            if let Some(pos) = map.iter().position(|(ek, _)| ek == k) {
                map.remove(pos);
                true
            } else {
                false
            }
        }
        (PropNode::List(list), PropStep::Index(i)) if *i < list.len() => {
            list.remove(*i);
            true
        }
        _ => false,
    }
}

fn emit_yaml_map_nl(entries: &[(String, PropNode)], nl: &str) -> String {
    let mut out = String::new();
    emit_map_entries(entries, 0, nl, &mut out);
    out
}

fn emit_map_entries(entries: &[(String, PropNode)], indent: usize, nl: &str, out: &mut String) {
    for (key, value) in entries {
        write_indent(out, indent);
        emit_map_entry_rest(key, value, indent, nl, out);
    }
}

fn emit_map_entry_rest(key: &str, value: &PropNode, indent: usize, nl: &str, out: &mut String) {
    out.push_str(&format_yaml_key(key));
    match value {
        PropNode::Scalar(PropScalar::Null) => {
            out.push(':');
            out.push_str(nl);
        }
        PropNode::Scalar(scalar) => {
            out.push_str(": ");
            out.push_str(&format_yaml_scalar(scalar, false));
            out.push_str(nl);
        }
        PropNode::List(items) => {
            if items.is_empty() {
                out.push_str(": []");
                out.push_str(nl);
            } else if let Some(inline) = try_inline_list(items) {
                out.push_str(": ");
                out.push_str(&inline);
                out.push_str(nl);
            } else {
                out.push(':');
                out.push_str(nl);
                emit_block_list(items, indent + 2, nl, out);
            }
        }
        PropNode::Map(map) => {
            if map.is_empty() {
                out.push_str(": {}");
                out.push_str(nl);
            } else {
                out.push(':');
                out.push_str(nl);
                emit_map_entries(map, indent + 2, nl, out);
            }
        }
    }
}

fn emit_block_list(items: &[PropNode], indent: usize, nl: &str, out: &mut String) {
    for item in items {
        write_indent(out, indent);
        match item {
            PropNode::Scalar(scalar) => {
                out.push_str("- ");
                out.push_str(&format_yaml_scalar(scalar, false));
                out.push_str(nl);
            }
            PropNode::List(sub) => {
                if sub.is_empty() {
                    out.push_str("- []");
                    out.push_str(nl);
                } else if let Some(inline) = try_inline_list(sub) {
                    out.push_str("- ");
                    out.push_str(&inline);
                    out.push_str(nl);
                } else {
                    out.push('-');
                    out.push_str(nl);
                    emit_block_list(sub, indent + 2, nl, out);
                }
            }
            PropNode::Map(map) => {
                if map.is_empty() {
                    out.push_str("- {}");
                    out.push_str(nl);
                } else {
                    out.push_str("- ");
                    let (k0, v0) = &map[0];
                    emit_map_entry_rest(k0, v0, indent + 2, nl, out);
                    if map.len() > 1 {
                        emit_map_entries(&map[1..], indent + 2, nl, out);
                    }
                }
            }
        }
    }
}

fn try_inline_list(items: &[PropNode]) -> Option<String> {
    if items.is_empty() || items.len() > 6 {
        return None;
    }
    let mut parts = Vec::with_capacity(items.len());
    let mut total_len = 2; // '[' + ']'
    for (idx, item) in items.iter().enumerate() {
        let PropNode::Scalar(scalar) = item else {
            return None;
        };
        if let PropScalar::Text(s) = scalar
            && s.contains(['\n', '\r'])
        {
            return None;
        }
        let formatted = format_yaml_scalar(scalar, true);
        if idx > 0 {
            total_len += 2;
        }
        total_len += formatted.len();
        if total_len > 60 {
            return None;
        }
        parts.push(formatted);
    }
    Some(format!("[{}]", parts.join(", ")))
}

fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn is_yaml_indicator(c: char) -> bool {
    matches!(
        c,
        '-' | '?'
            | ':'
            | ','
            | '['
            | ']'
            | '{'
            | '}'
            | '#'
            | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '\''
            | '"'
            | '%'
            | '@'
            | '`'
    )
}

fn format_yaml_key(key: &str) -> String {
    let needs_quote = key.is_empty()
        || key != key.trim()
        || key.starts_with(is_yaml_indicator)
        || key.starts_with("---")
        || key.starts_with("...")
        || key.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    ':' | '#' | '"' | '\'' | '\\' | '[' | ']' | '{' | '}' | ','
                )
        })
        || !matches!(
            Scalar::parse_from_cow(Cow::Borrowed(key)),
            Scalar::String(_)
        );

    if !needs_quote {
        let probe = format!("{key}: 1");
        if let Ok(docs) = load_yaml(&probe)
            && let Some(doc) = docs.first()
            && doc.as_mapping_get(key).is_some()
        {
            return key.to_string();
        }
    }
    quote_yaml_str(key)
}

fn format_yaml_scalar(scalar: &PropScalar, in_flow: bool) -> String {
    match scalar {
        PropScalar::Null => "null".to_string(),
        PropScalar::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        PropScalar::Number(n) => {
            let parsed = Scalar::parse_from_cow(Cow::Borrowed(n));
            if matches!(parsed, Scalar::Integer(_) | Scalar::FloatingPoint(_)) {
                n.clone()
            } else {
                quote_yaml_str(n)
            }
        }
        PropScalar::Text(s) => format_yaml_text(s, in_flow),
    }
}

fn format_yaml_text(s: &str, in_flow: bool) -> String {
    let needs_quote = s.is_empty()
        || s != s.trim()
        || s.starts_with(is_yaml_indicator)
        || s.starts_with("---")
        || s.starts_with("...")
        || s.ends_with(':')
        || s.contains(": ")
        || s.contains(" #")
        || s.chars().any(|c| c.is_control() || matches!(c, '"' | '\\'))
        || (in_flow
            && s.chars()
                .any(|c| matches!(c, ',' | '[' | ']' | '{' | '}' | ':')))
        || !matches!(Scalar::parse_from_cow(Cow::Borrowed(s)), Scalar::String(_));

    if !needs_quote && plain_text_roundtrips(s, in_flow) {
        return s.to_string();
    }
    quote_yaml_str(s)
}

fn plain_text_roundtrips(s: &str, in_flow: bool) -> bool {
    let probe = if in_flow {
        format!("k: [{s}]")
    } else {
        format!("k: {s}")
    };
    let Ok(docs) = load_yaml(&probe) else {
        return false;
    };
    let Some(doc) = docs.first() else {
        return false;
    };
    let Some(val) = doc.as_mapping_get("k") else {
        return false;
    };
    if in_flow {
        val.as_vec()
            .and_then(|items| items.first())
            .and_then(|item| item.as_str())
            == Some(s)
    } else {
        val.as_str() == Some(s)
    }
}

fn quote_yaml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => {
                let code = c as u32;
                if code <= 0xffff {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let _ = write!(out, "\\U{code:08x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_that_cannot_keep_both_keys_leaves_the_note_alone() {
        let note = "---\n{1: a, '1': b}\n---\nBody\n";
        assert_eq!(parse_front_matter_tree(note).len(), 2);
        assert_eq!(
            set_prop_at(note, &[PropStep::Key("z".into())], p_num("1")),
            note
        );
        assert!(set_props(note, vec![("z".into(), Some(p_num("1")))]).is_err());
    }

    #[test]
    fn random_property_edits_keep_every_other_entry() {
        let mut seed = 17_u64;
        let mut pick = |count: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as usize % count
        };
        let keys = ["project", "雪", "a:b", "it's", "a\"b", "a # b"];
        for _ in 0..64 {
            let key = keys[pick(keys.len())];
            let path = [PropStep::Key(key.into())];
            let nl = ["\n", "\r\n"][pick(2)];
            let other = format!("{key}:code");
            let raw = if key.contains(" #") || pick(2) == 0 {
                quote_yaml_str(&other)
            } else {
                other
            };
            let base = format!(
                "{raw}: 42 # keep\nid: 12345678901234567890\nversion: 1.10\ncopy: &a [1, 2]\nalias: *a\nblock: |\n  first\n  second\n"
            );
            let value = p_text("Atlas");
            for (old, new) in [
                ("", Some(value.clone())),
                ("old", None),
                (
                    "[one]",
                    Some(PropNode::List(vec![p_text("one"), value.clone()])),
                ),
                (
                    "{a: 1}",
                    Some(PropNode::Map(vec![
                        ("a".into(), p_num("1")),
                        ("b".into(), value.clone()),
                    ])),
                ),
            ] {
                let line = if old.is_empty() {
                    String::new()
                } else {
                    format!("{}: {old}\n", quote_yaml_str(key))
                };
                let note = format!("---\n{base}{line}---\nBody\n").replace('\n', nl);
                let mut want = parse_front_matter_tree(&note);
                assert_eq!(want.len(), 6 + usize::from(!old.is_empty()), "{note}");
                want.retain(|(k, _)| k != key);
                if let Some(v) = new.clone() {
                    want.push((key.into(), v));
                }
                let check = |edited: String| {
                    assert_eq!(parse_front_matter_tree(&edited), want, "{note} -> {edited}");
                    assert!(
                        edited.starts_with(&format!("---{nl}{}", base.replace('\n', nl))),
                        "{note} -> {edited}"
                    );
                    assert!(edited.ends_with(&format!("---{nl}Body{nl}")));
                };
                match old {
                    "" => {
                        check(set_prop_at(&note, &path, value.clone()));
                        check(add_map_entry(&note, &[], key, value.clone()));
                    }
                    "old" => check(remove_prop_at(&note, &path).unwrap()),
                    "[one]" => check(push_list_item(&note, &path, value.clone())),
                    _ => check(add_map_entry(&note, &path, "b", value.clone())),
                }
                check(set_props(&note, vec![(key.into(), new)]).unwrap());
            }
        }
    }

    #[test]
    fn set_props_touches_only_what_changes() {
        let text = |s: &str| Some(PropNode::Scalar(PropScalar::Text(s.into())));
        let set = |note: &str, props: &[(&str, Option<PropNode>)]| {
            let props = props.iter().map(|(k, v)| (k.to_string(), v.clone()));
            set_props(note, props.collect())
        };
        let note = "---\ntags:   [a, b] # mine\nupdated: 2026-12-23\n---\nBody\n";
        assert_eq!(
            set(note, &[("updated", text("2026-12-24")), ("gone", None)]).unwrap(),
            note.replace("23", "24")
        );
        assert_eq!(set(note, &[("updated", text("2026-12-23"))]).unwrap(), note);
        assert_eq!(
            set("Body\n", &[("updated", text("2026-12-24"))]).unwrap(),
            "---\nupdated: 2026-12-24\n---\nBody\n"
        );
        assert_eq!(
            set("---\na: 1\n---\nBody\n", &[("a", None)]).unwrap(),
            "Body\n"
        );
        assert_eq!(
            set(
                "---\na: 1\n---\n---\nb: 1\n---\n",
                &[("a", None), ("b", text("c"))]
            )
            .unwrap(),
            "---\nb: c\n---\n---\nb: 1\n---\n"
        );
        let block = "---\na: 1\n---\n---\nb: 1\n---\n";
        assert!(set(block, &[("a", None), ("b", None)]).is_err());
        assert!(set("---\na: [\n---\nBody\n", &[("a", text("b"))]).is_err());
        assert!(set("Body\n", &[(" ", text("c"))]).is_err());
    }

    #[test]
    fn wrapped_text_and_flow_keys_cannot_hide_a_deep_list() {
        let tab = format!("---\t{}x", "- ".repeat(10000));
        assert!(crate::parse::load_yaml(&tab).is_err());
        for prefix in [
            "a: x\n  'y\nb:\n  ",
            "a: x\n  [y\nb:\n  ",
            "a: {b:'c}\nb:\n  ",
            "---\t\n",
        ] {
            let body = format!("{prefix}{}x", "- ".repeat(10000));
            let why = crate::parse::load_yaml(&body).unwrap_err();
            assert!(why.contains("lists inside lists"), "{prefix}: {why}");
        }
    }

    #[test]
    fn wrapped_plain_text_keeps_quotes_and_brackets() {
        for end in ["'90s computing", "[1] see note"] {
            let text = format!("---\nsummary: A history of\n  {end}\nnext: [one]\n---\n");
            let tree = try_front_matter_tree(&text).unwrap();
            assert_eq!(tree[0].1, p_text(&format!("A history of {end}")));
            assert_eq!(tree.len(), 2);
        }
    }

    #[test]
    fn a_duplicate_key_with_an_alias_is_a_yaml_error() {
        let text = "---\na: &x one\nb: 1\nb: *x\n---\n";
        assert_eq!(
            try_front_matter_tree(text).unwrap_err(),
            crate::parse::INVALID_YAML
        );
    }

    #[test]
    fn mapping_keys_and_compact_flow_values_count_copies() {
        let key = "a".repeat(100000);
        for body in [
            format!("? &x \"{key}\"\n: [{}]", "*x, ".repeat(12)),
            format!("a: &x \"{key}\"\nb: [{}]", "{\"k\":*x},".repeat(12)),
        ] {
            assert!(
                matches!(crate::parse::load_yaml(&body),Err(why) if why.contains("Use fewer repeated values"))
            );
        }
        let implicit = format!("&x \"{key}\" : [{}]", "*x, ".repeat(12));
        assert!(crate::parse::load_yaml(&implicit).is_err());
    }

    #[test]
    fn a_full_page_of_yaml_marks_stops_in_seconds() {
        let marks = (b'!'..=b'~')
            .filter(u8::is_ascii_punctuation)
            .map(|c| (c as char).to_string());
        for mark in marks.chain(
            [
                "- ", "? ", ": ", " ", "\n", "[a, ", "[]", "\t", "a: ", "a\n",
            ]
            .map(String::from),
        ) {
            let body = mark.repeat(256 * 1024 / mark.len());
            let start = std::time::Instant::now();
            let _ = crate::parse::load_yaml(&body);
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "{mark}"
            );
        }
    }

    #[test]
    fn punctuation_in_normal_yaml_is_not_a_repeated_value() {
        let text = format!(
            "---\nurl: https://example.org/?a=1&b=2\nname: \"A & B\"\ntitle: '***bold***'\nbody: |\n  {}\n# {}\n---\n",
            "&a *a ".repeat(80),
            "****".repeat(80)
        );
        assert_eq!(try_front_matter_tree(&text).unwrap().len(), 4);
    }

    #[test]
    fn only_collections_count_as_yaml_levels() {
        let text = format!(
            "---\na: 'first\n  {}'\nb: [O'Reilly] # Book\nc: [O'Reilly] # {}\nd: \"- - - -\"\n---\n",
            "[".repeat(80),
            "[".repeat(90)
        );
        assert_eq!(try_front_matter_tree(&text).unwrap().len(), 4);
        let text = format!("---\na: {}x{}\n---\n", "[".repeat(64), "]".repeat(64));
        assert!(try_front_matter_tree(&text).unwrap_err().contains("64"));
        let text = format!("---\na: [a', {}x{}]\n---\n", "[".repeat(64), "]".repeat(64));
        assert!(try_front_matter_tree(&text).unwrap_err().contains("64"));
        let list = (0..31)
            .map(|n| format!("{}- key:\n", "  ".repeat(n)))
            .collect::<String>();
        assert!(try_front_matter_tree(&format!("---\na:\n{list}---\n")).is_ok());
        let nested = (0..40)
            .map(|n| format!("{}- a{n}:\n", "  ".repeat(n)))
            .collect::<String>();
        assert!(
            try_front_matter_tree(&format!("---\na:\n{nested}---\n"))
                .unwrap_err()
                .contains("64")
        );
    }

    #[test]
    fn nesting_also_counts_levels_inside_an_alias() {
        let mut body = String::from("---\na0: &x0 [data]\n");
        for i in 1..300 {
            body.push_str(&format!("a{i}: &x{i} [*x{}]\n", i - 1));
        }
        body.push_str("---\n");
        assert!(try_front_matter_tree(&body).unwrap_err().contains("64"));
    }

    #[test]
    fn an_anchor_on_a_list_item_ends_before_its_sibling() {
        let text = format!(
            "---\nitems:\n- &long {}\n{}---\n",
            "x".repeat(80000),
            "- *long\n".repeat(30)
        );
        assert!(matches!(try_front_matter_tree(&text),Err(why) if why.contains("alias")));
    }

    #[test]
    fn inline_aliases_cannot_repeat_a_large_string() {
        let text = format!(
            "---\na: [&long {}, {}]\n---\n",
            "x".repeat(80000),
            "*long, ".repeat(30)
        );
        assert!(try_front_matter_tree(&text).unwrap_err().contains("alias"));
        let text = format!(
            "---\na: &long {}\nb: [{}]\n---\n",
            "x".repeat(80000),
            "{k: *long}, ".repeat(30)
        );
        assert!(try_front_matter_tree(&text).unwrap_err().contains("alias"));
    }

    #[test]
    fn repeated_aliases_charge_the_text_they_copy() {
        let mut body = String::from("---\na0: &x0 [data]\n");
        for i in 1..40 {
            let prev = i - 1;
            body.push_str(&format!("a{i}: &x{i} [*x{prev}, *x{prev}]\n"));
        }
        body.push_str("---\n");
        assert!(try_front_matter_tree(&body).unwrap_err().contains("alias"));
        let text = format!(
            "---\na: &a [one]\nb: &b [two]\nc: [{}]\nd: {}\n---\n",
            "*a, *b,".repeat(500),
            "x".repeat(80000)
        );
        assert!(try_front_matter_tree(&text).is_ok());
    }

    #[test]
    fn unused_anchors_have_a_memory_limit() {
        let body: String = (0..2000)
            .map(|i| format!("key{i}: &anchor{i} text\n"))
            .collect();
        assert!(try_front_matter_tree(&format!("---\n{body}---\n")).is_err());
    }

    #[test]
    fn a_block_or_comment_cannot_add_open_brackets_to_later_lines() {
        for prefix in ["a: |\n  ", "a: >\n  ", "a: x # "] {
            let text = format!("---\n{prefix}{}\nnext: [one]\n---\n", "[".repeat(80));
            assert_eq!(try_front_matter_tree(&text).unwrap().len(), 2);
        }
    }

    #[test]
    fn comment_search_stops_after_64_candidates() {
        let entry = format!("title: \"{}\" # last", " #".repeat(64));
        assert_eq!(first_line_comment(&entry), None);
    }

    #[test]
    fn quoted_brackets_and_small_aliases_are_still_properties() {
        let text = format!(
            "---\na: &x \"{}\"\nb: [{}]\n---\n",
            "[".repeat(100),
            "*x,".repeat(25)
        );
        let tree = try_front_matter_tree(&text).unwrap();
        assert_eq!(
            tree[1].1,
            PropNode::List(vec![p_text(&"[".repeat(100)); 25])
        );
        let text = format!("---\na: {}x{}\n---\n", "[".repeat(63), "]".repeat(63));
        assert_eq!(try_front_matter_tree(&text).unwrap().len(), 1);
    }

    #[test]
    fn front_matter_limits_keep_the_note_and_refuse_edits() {
        for (body, reason) in [
            (format!("a: {}", "x".repeat(256 * 1024)), "256"),
            (format!("a:\n  {}x", "- ".repeat(65)), "64"),
            (format!("{}x", "? ".repeat(65)), "64"),
            (format!("a:\n  {}x", "- ? ".repeat(5000)), "64"),
            (format!("a: {}x{}", "[".repeat(65), "]".repeat(65)), "64"),
            (
                (0..65).map(|n| format!("{}a:\n", " ".repeat(n))).collect(),
                "64",
            ),
            (
                format!("a: &a {}\nb: [{}]", "x".repeat(2048), "*a,".repeat(600)),
                "alias",
            ),
        ] {
            let text = format!("---\n{body}\n---\n# Body\n#keep");
            let note = crate::parse(&text);
            assert!(note.properties.is_empty());
            assert_eq!(note.tags, ["keep"]);
            assert_eq!(note.headings[0].text, "Body");
            assert!(crate::parse_front_matter(&text).is_empty());
            assert!(parse_front_matter_tree(&text).is_empty());
            let path = [PropStep::Key("a".into())];
            let err = try_front_matter_tree(&text).unwrap_err();
            assert_eq!(p_text("x").try_set_at(&text, &path), Err(err));
            assert!(err.contains(reason), "{err}");
            assert_eq!(remove_prop_at(&text, &path), Err(err));
            assert_eq!(set_props(&text, vec![("a".into(), None)]), Err(err.into()));
            assert_eq!(
                crate::set_front_matter_status(&text, crate::TaskStatus::Done, "2026-12-25"),
                Err(err)
            );
        }
    }

    fn p_text(s: &str) -> PropNode {
        PropNode::Scalar(PropScalar::Text(s.into()))
    }

    fn p_num(s: &str) -> PropNode {
        PropNode::Scalar(PropScalar::Number(s.into()))
    }

    fn p_bool(b: bool) -> PropNode {
        PropNode::Scalar(PropScalar::Bool(b))
    }

    #[test]
    fn parses_tree_preserving_order_types_and_nesting() {
        let note = "\
---
status: in-progress
count: 42
ratio: 1.5
done: false
empty:
tags: [a, b]
meta:
  author: Alice
  flags: []
  extra: {}
items:
  - name: first
    scores: [1, 2]
  - name: second
    nested:
      ok: true
---
Body
";
        let tree = parse_front_matter_tree(note);
        assert_eq!(
            tree,
            vec![
                ("status".into(), p_text("in-progress")),
                ("count".into(), p_num("42")),
                ("ratio".into(), p_num("1.5")),
                ("done".into(), p_bool(false)),
                ("empty".into(), PropNode::Scalar(PropScalar::Null)),
                (
                    "tags".into(),
                    PropNode::List(vec![p_text("a"), p_text("b")])
                ),
                (
                    "meta".into(),
                    PropNode::Map(vec![
                        ("author".into(), p_text("Alice")),
                        ("flags".into(), PropNode::List(vec![])),
                        ("extra".into(), PropNode::Map(vec![])),
                    ])
                ),
                (
                    "items".into(),
                    PropNode::List(vec![
                        PropNode::Map(vec![
                            ("name".into(), p_text("first")),
                            (
                                "scores".into(),
                                PropNode::List(vec![p_num("1"), p_num("2")])
                            ),
                        ]),
                        PropNode::Map(vec![
                            ("name".into(), p_text("second")),
                            (
                                "nested".into(),
                                PropNode::Map(vec![("ok".into(), p_bool(true))])
                            ),
                        ]),
                    ])
                ),
            ]
        );
    }

    #[test]
    fn parse_returns_empty_for_missing_invalid_or_non_map_front_matter() {
        assert!(parse_front_matter_tree("# Plain note\n---\nk: v\n---\n").is_empty());
        assert!(parse_front_matter_tree("---\n: bad [\n---\n").is_empty());
        assert!(parse_front_matter_tree("---\n- one\n- two\n---\n").is_empty());
        assert!(parse_front_matter_tree("---\n---\n").is_empty());
    }

    #[test]
    fn scalar_from_input_distinguishes_null_bool_numbers_and_dates() {
        assert_eq!(scalar_from_input(""), PropScalar::Null);
        assert_eq!(scalar_from_input("   "), PropScalar::Null);
        assert_eq!(scalar_from_input("true"), PropScalar::Bool(true));
        assert_eq!(scalar_from_input("false"), PropScalar::Bool(false));
        assert_eq!(scalar_from_input("42"), PropScalar::Number("42".into()));
        assert_eq!(scalar_from_input(" -7 "), PropScalar::Number("-7".into()));
        assert_eq!(scalar_from_input("3.14"), PropScalar::Number("3.14".into()));
        assert_eq!(scalar_from_input("1e5"), PropScalar::Number("1e5".into()));
        assert_eq!(
            scalar_from_input("2026-12-16"),
            PropScalar::Text("2026-12-16".into())
        );
        assert_eq!(scalar_from_input("inf"), PropScalar::Text("inf".into()));
        assert_eq!(scalar_from_input("NaN"), PropScalar::Text("NaN".into()));
        assert_eq!(scalar_from_input("1e500"), PropScalar::Text("1e500".into()));
        assert_eq!(scalar_from_input("1.2.3"), PropScalar::Text("1.2.3".into()));
        assert_eq!(scalar_from_input("True"), PropScalar::Text("True".into()));
    }

    #[test]
    fn round_trips_full_tree_through_emitter() {
        let entries = vec![
            ("title".into(), p_text("Plan")),
            ("done".into(), p_bool(true)),
            ("count".into(), p_num("7")),
            ("blank".into(), PropNode::Scalar(PropScalar::Null)),
            (
                "tags".into(),
                PropNode::List(vec![p_text("a"), p_text("b")]),
            ),
            ("empty_list".into(), PropNode::List(vec![])),
            ("empty_map".into(), PropNode::Map(vec![])),
            (
                "long_list".into(),
                PropNode::List((0..8).map(|i| p_text(&format!("item-{i}"))).collect()),
            ),
            (
                "nested".into(),
                PropNode::Map(vec![
                    ("flag".into(), p_bool(false)),
                    (
                        "rows".into(),
                        PropNode::List(vec![
                            PropNode::Map(vec![
                                ("id".into(), p_num("1")),
                                ("label".into(), p_text("alpha")),
                            ]),
                            PropNode::Map(vec![
                                ("id".into(), p_num("2")),
                                ("label".into(), p_text("beta")),
                            ]),
                        ]),
                    ),
                ]),
            ),
        ];
        let yaml = emit_yaml_map(&entries);
        let note = format!("---\n{yaml}---\nBody\n");
        assert_eq!(parse_front_matter_tree(&note), entries);
    }

    #[test]
    fn set_prop_at_edits_nested_map_list_bool_and_creates_front_matter() {
        let note = "---\nmeta:\n  author: Alice\n  active: false\ntags: [one, two]\n---\nBody\n";
        let n1 = set_prop_at(
            note,
            &[PropStep::Key("meta".into()), PropStep::Key("author".into())],
            p_text("Bob"),
        );
        let n2 = set_prop_at(
            &n1,
            &[PropStep::Key("meta".into()), PropStep::Key("active".into())],
            p_bool(true),
        );
        let n3 = set_prop_at(
            &n2,
            &[PropStep::Key("tags".into()), PropStep::Index(1)],
            p_text("updated"),
        );
        let tree = parse_front_matter_tree(&n3);
        assert_eq!(
            tree,
            vec![
                (
                    "meta".into(),
                    PropNode::Map(vec![
                        ("author".into(), p_text("Bob")),
                        ("active".into(), p_bool(true)),
                    ])
                ),
                (
                    "tags".into(),
                    PropNode::List(vec![p_text("one"), p_text("updated")])
                ),
            ]
        );
        assert!(n3.ends_with("---\nBody\n"));

        let plain = "# Heading\nText\n";
        let created = set_prop_at(plain, &[PropStep::Key("status".into())], p_text("todo"));
        assert_eq!(created, "---\nstatus: todo\n---\n# Heading\nText\n");
    }

    #[test]
    fn push_remove_and_drop_empty_front_matter() {
        let note = "---\ntags: [a]\nmeta:\n  one: 1\n  two: 2\n---\nBody\n";
        let pushed = push_list_item(note, &[PropStep::Key("tags".into())], p_text("b"));
        assert_eq!(
            parse_front_matter_tree(&pushed)[0],
            (
                "tags".into(),
                PropNode::List(vec![p_text("a"), p_text("b")])
            )
        );

        let rm_item =
            remove_prop_at(&pushed, &[PropStep::Key("tags".into()), PropStep::Index(0)]).unwrap();
        assert_eq!(
            parse_front_matter_tree(&rm_item)[0],
            ("tags".into(), PropNode::List(vec![p_text("b")]))
        );

        let rm_nested = remove_prop_at(
            &rm_item,
            &[PropStep::Key("meta".into()), PropStep::Key("one".into())],
        )
        .unwrap();
        assert_eq!(
            parse_front_matter_tree(&rm_nested)[1],
            (
                "meta".into(),
                PropNode::Map(vec![("two".into(), p_num("2"))])
            )
        );

        let rm_meta = remove_prop_at(&rm_nested, &[PropStep::Key("meta".into())]).unwrap();
        let dropped = remove_prop_at(&rm_meta, &[PropStep::Key("tags".into())]).unwrap();
        assert_eq!(dropped, "Body\n");
    }

    #[test]
    fn add_map_entry_at_root_and_nested_and_rejects_bad_keys() {
        let plain = "Body\n";
        let added_root = add_map_entry(plain, &[], "meta", PropNode::Map(vec![]));
        assert_eq!(added_root, "---\nmeta: {}\n---\nBody\n");

        let added_nested = add_map_entry(
            &added_root,
            &[PropStep::Key("meta".into())],
            "owner",
            p_text("Ray"),
        );
        assert_eq!(
            parse_front_matter_tree(&added_nested),
            vec![(
                "meta".into(),
                PropNode::Map(vec![("owner".into(), p_text("Ray"))])
            )]
        );

        // Duplicate key in add_map_entry is ignored without overwriting the existing value.
        let dup_nested = add_map_entry(
            &added_nested,
            &[PropStep::Key("meta".into())],
            "owner",
            p_text("Ada"),
        );
        assert_eq!(dup_nested, added_nested);

        assert_eq!(
            add_map_entry(&added_nested, &[], "", p_text("x")),
            added_nested
        );
        assert_eq!(
            add_map_entry(&added_nested, &[], "bad\nkey", p_text("x")),
            added_nested
        );
        assert_eq!(
            add_map_entry(&added_nested, &[], "bad\rkey", p_text("x")),
            added_nested
        );
    }

    #[test]
    fn editing_one_key_preserves_unrelated_comments_numbers_and_formatting() {
        let note = "---\n# keep comment\nzip: 00501\nratio: 1.0\nsci: 1e5\nhex: 0x1F\nbig: 12345678901234567890\nnote_block: |\n  line one\n  line two\ntitle: old\n---\nBody\n";
        let edited = set_prop_at(note, &[PropStep::Key("title".into())], p_text("new"));
        assert!(edited.contains("# keep comment\n"));
        assert!(edited.contains("zip: 00501\n"));
        assert!(edited.contains("ratio: 1.0\n"));
        assert!(edited.contains("sci: 1e5\n"));
        assert!(edited.contains("hex: 0x1F\n"));
        assert!(edited.contains("big: 12345678901234567890\n"));
        assert!(edited.contains("note_block: |\n  line one\n  line two\n"));
        assert!(edited.contains("title: new\n"));

        // Editing a middle key keeps comments and blank lines before the next key.
        let mid = "---\na: 1\n\n# about b\nb: 2\n---\nBody\n";
        let mid_edited = set_prop_at(mid, &[PropStep::Key("a".into())], p_text("x"));
        assert_eq!(mid_edited, "---\na: x\n\n# about b\nb: 2\n---\nBody\n");

        // A comment on the edited line stays, and a `#` inside a value is not one.
        for (old, new) in [
            ("a: 1 # why", "a: x # why"),
            ("a: \"b # c\" # don't", "a: x # don't"),
            ("a: # why\n  - b", "a: x # why"),
            ("a: [b, c] # why", "a: x # why"),
            ("a: 'it''s # b' # why", "a: x # why"),
            ("a: [\"b # c\"] # why", "a: x # why"),
            ("a: 1\t# why", "a: x # why"),
            ("a: [\"b # c\"]", "a: x"),
            ("a: \"b # c\"", "a: x"),
            ("a: b#c", "a: x"),
        ] {
            let edited = set_prop_at(
                &format!("---\r\n{old}\r\nz: 1\r\n---\r\n"),
                &[PropStep::Key("a".into())],
                p_text("x"),
            );
            assert_eq!(edited, format!("---\r\n{new}\r\nz: 1\r\n---\r\n"));
        }

        // Editing an anchored key falls back safely so aliases elsewhere remain valid YAML.
        let anchored = "---\na: &x 1\nb: *x\n---\nBody\n";
        let anchored_edited = set_prop_at(anchored, &[PropStep::Key("a".into())], p_text("2"));
        let parsed = parse_front_matter_tree(&anchored_edited);
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn quoting_edge_cases_round_trip_with_saphyr() {
        let tricky_entries = vec![
            ("true_str".into(), p_text("true")),
            ("num_str".into(), p_text("123")),
            ("null_str".into(), p_text("null")),
            ("tilde".into(), p_text("~")),
            ("empty_str".into(), p_text("")),
            ("colon_space".into(), p_text("a: b")),
            ("hash_space".into(), p_text("a #b")),
            ("unbalanced".into(), p_text("\"unbalanced")),
            ("multiline".into(), p_text("line 1\nline 2")),
            ("padded".into(), p_text(" padded ")),
            ("lead_dash".into(), p_text("- item")),
            ("a:b".into(), p_text("val")),
            ("a #b".into(), p_text("val2")),
            (" key ".into(), p_text("val3")),
            (
                "flow_tricky".into(),
                PropNode::List(vec![p_text("a, b"), p_text("[x]"), p_text("true")]),
            ),
        ];
        let yaml = emit_yaml_map(&tricky_entries);
        let note = format!("---\n{yaml}---\nBody\n");
        assert_eq!(parse_front_matter_tree(&note), tricky_entries);

        let tricky_keys = vec![
            ("null".into(), p_text("v1")),
            ("~".into(), p_text("v2")),
            ("true".into(), p_text("v3")),
            ("123".into(), p_text("v4")),
            ("-dash".into(), p_text("v5")),
            ("---".into(), p_text("v6")),
            ("...".into(), p_text("v7")),
        ];
        let key_note = format!("---\n{}---\n", emit_yaml_map(&tricky_keys));
        assert_eq!(parse_front_matter_tree(&key_note), tricky_keys);
    }

    #[test]
    fn nested_block_collections_and_invalid_front_matter_edits() {
        let nested_entries = vec![(
            "matrix".into(),
            PropNode::List(vec![PropNode::List(
                (0..7).map(|i| p_text(&format!("long-cell-{i}"))).collect(),
            )]),
        )];
        let matrix_note = format!("---\n{}---\n", emit_yaml_map(&nested_entries));
        assert_eq!(parse_front_matter_tree(&matrix_note), nested_entries);

        let map_with_block_child = vec![(
            "items".into(),
            PropNode::List(vec![PropNode::Map(vec![
                (
                    "tags".into(),
                    PropNode::List((0..7).map(|i| p_text(&format!("tag-{i}"))).collect()),
                ),
                ("name".into(), p_text("first")),
            ])]),
        )];
        let map_note = format!("---\n{}---\n", emit_yaml_map(&map_with_block_child));
        assert_eq!(parse_front_matter_tree(&map_note), map_with_block_child);

        let invalid = "---\n: bad [\n---\nBody\n";
        assert_eq!(
            set_prop_at(invalid, &[PropStep::Key("k".into())], p_text("v")),
            invalid
        );
        let broken_yaml = "---\n[unclosed\n---\nBody\n";
        assert_eq!(
            set_prop_at(broken_yaml, &[PropStep::Key("k".into())], p_text("v")),
            broken_yaml
        );
        assert_eq!(
            add_map_entry(broken_yaml, &[], "k", p_text("v")),
            broken_yaml
        );
        let seq_root = "---\n- one\n---\nBody\n";
        assert_eq!(add_map_entry(seq_root, &[], "k", p_text("v")), seq_root);
        let empty_fm = "---\n---\nBody\n";
        assert_eq!(
            set_prop_at(empty_fm, &[PropStep::Key("k".into())], p_text("v")),
            "---\nk: v\n---\nBody\n"
        );
        let no_eof_nl = "---\nk: old\n---";
        assert_eq!(
            set_prop_at(no_eof_nl, &[PropStep::Key("k".into())], p_text("new")),
            "---\nk: new\n---"
        );
    }

    #[test]
    fn preserves_bom_and_crlf() {
        let note = "\u{feff}---\r\nstatus: todo\r\ntags: [a]\r\n---\r\nBody\r\n";
        let updated = set_prop_at(note, &[PropStep::Key("status".into())], p_text("done"));
        assert_eq!(
            updated,
            "\u{feff}---\r\nstatus: done\r\ntags: [a]\r\n---\r\nBody\r\n"
        );

        let plain = "\u{feff}# Title\r\nBody\r\n";
        let created = add_map_entry(plain, &[], "status", p_text("todo"));
        assert_eq!(
            created,
            "\u{feff}---\r\nstatus: todo\r\n---\r\n# Title\r\nBody\r\n"
        );

        let one = "\u{feff}---\r\nstatus: todo\r\n---\r\nBody\r\n";
        let dropped = remove_prop_at(one, &[PropStep::Key("status".into())]).unwrap();
        assert_eq!(dropped, "\u{feff}Body\r\n");
    }
}
