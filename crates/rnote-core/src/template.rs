//! Any-file template prompt extraction and placeholder expansion.

use std::collections::{HashMap, HashSet};

use crate::config::format_date;

/// Metadata and timestamp context supplied when expanding a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateContext {
    pub title: String,
    pub folder: String,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
    pub uuid: String,
}

/// Prompt placeholder (`{{?name}}` or `{{?name:default}}`) found in a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatePrompt {
    pub name: String,
    pub default: Option<String>,
}

/// Expanded template text and the byte offset of the first `{{cursor}}` marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTemplate {
    pub text: String,
    pub cursor: Option<usize>,
}

fn next_placeholder(src: &str, mut pos: usize) -> Option<(usize, usize, &str)> {
    while let Some(rel_open) = src[pos..].find("{{") {
        let open = pos + rel_open;
        if src[open..].starts_with("{{{") {
            pos = open + 1;
            continue;
        }
        let after_open = open + 2;
        let rel_close = src[after_open..].find("}}")?;
        let close = after_open + rel_close;
        let inner = &src[after_open..close];
        if inner.contains(['\n', '\r']) {
            pos = after_open;
            continue;
        }
        if let Some(sub) = inner.find("{{") {
            pos = after_open + sub;
            continue;
        }
        return Some((open, close + 2, inner));
    }
    None
}

fn parse_prompt(inner: &str) -> Option<(&str, Option<&str>)> {
    let rest = inner.strip_prefix('?')?;
    let (name, default) = match rest.split_once(':') {
        Some((n, d)) => (n, Some(d)),
        None => (rest, None),
    };
    if name.is_empty() {
        return None;
    }
    Some((name, default))
}

/// Finds unique `{{?name}}` and `{{?name:default}}` placeholders in order of first appearance.
pub fn find_prompts(src: &str) -> Vec<TemplatePrompt> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 0;
    while let Some((_, end, inner)) = next_placeholder(src, pos) {
        if let Some((name, default)) = parse_prompt(inner)
            && seen.insert(name)
        {
            out.push(TemplatePrompt {
                name: name.to_string(),
                default: default.map(str::to_string),
            });
        }
        pos = end;
    }
    out
}

/// Expands template placeholders in any text file without touching unknown `{{name}}` tags.
pub fn render_template(
    src: &str,
    ctx: &TemplateContext,
    prompts: &HashMap<String, String>,
    resolve_var: impl Fn(&str) -> Option<String>,
) -> RenderedTemplate {
    let mut out = String::with_capacity(src.len());
    let mut cursor = None;
    let mut pos = 0;

    while let Some((start, end, inner)) = next_placeholder(src, pos) {
        out.push_str(&src[pos..start]);
        if inner == "cursor" {
            if cursor.is_none() {
                cursor = Some(out.len());
            }
        } else if inner == "date" {
            out.push_str(&format_date(
                "YYYY-MM-DD",
                ctx.year,
                ctx.month,
                ctx.day,
                ctx.hour,
                ctx.min,
                ctx.sec,
            ));
        } else if let Some(fmt) = inner.strip_prefix("date:") {
            out.push_str(&format_date(
                fmt, ctx.year, ctx.month, ctx.day, ctx.hour, ctx.min, ctx.sec,
            ));
        } else if inner == "time" {
            out.push_str(&format_date(
                "HH:mm", ctx.year, ctx.month, ctx.day, ctx.hour, ctx.min, ctx.sec,
            ));
        } else if inner == "title" {
            out.push_str(&ctx.title);
        } else if inner == "folder" {
            out.push_str(&ctx.folder);
        } else if inner == "uuid" {
            out.push_str(&ctx.uuid);
        } else if let Some((name, default)) = parse_prompt(inner) {
            if let Some(val) = prompts.get(name) {
                out.push_str(val);
            } else if let Some(def) = default {
                out.push_str(def);
            }
        } else if inner.is_empty() || inner.starts_with('?') {
            out.push_str(&src[start..end]);
        } else if let Some(val) = prompts.get(inner) {
            out.push_str(val);
        } else if let Some(val) = resolve_var(inner) {
            out.push_str(&val);
        } else {
            out.push_str(&src[start..end]);
        }
        pos = end;
    }
    out.push_str(&src[pos..]);

    RenderedTemplate { text: out, cursor }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx() -> TemplateContext {
        TemplateContext {
            title: "Project Plan".into(),
            folder: "projects/alpha".into(),
            year: 2026,
            month: 12,
            day: 20,
            hour: 9,
            min: 5,
            sec: 42,
            uuid: "0194f0a0-0000-7000-8000-000000000001".into(),
        }
    }

    #[test]
    fn find_prompts_preserves_order_and_deduplicates() {
        let src = "Author: {{?author:Ray}}\nReviewer: {{?reviewer}}\nAgain: {{?author}}\nInvalid: {{?}} {{?:x}} {{?multi\nline}}\n";
        assert_eq!(
            find_prompts(src),
            vec![
                TemplatePrompt {
                    name: "author".into(),
                    default: Some("Ray".into()),
                },
                TemplatePrompt {
                    name: "reviewer".into(),
                    default: None,
                },
            ]
        );
    }

    #[test]
    fn render_template_expands_all_placeholders_and_tracks_first_cursor() {
        let src = "# {{title}}\nFolder: {{folder}}\nDate: {{date}} {{date:YYYY/MM/DD HH:mm:ss}} {{time}}\nID: {{uuid}}\nAuthor: {{?author:Anon}}\nRole: {{?role}}\nVar: {{custom}} {{unknown}}\nStart {{cursor}} mid {{cursor}} end\n";
        let mut prompts = HashMap::new();
        prompts.insert("author".into(), "Alice".into());
        let out = render_template(src, &sample_ctx(), &prompts, |name| {
            (name == "custom").then(|| "val".into())
        });
        assert_eq!(
            out.text,
            "# Project Plan\nFolder: projects/alpha\nDate: 2026-12-20 2026/12/20 09:05:42 09:05\nID: 0194f0a0-0000-7000-8000-000000000001\nAuthor: Alice\nRole: \nVar: val {{unknown}}\nStart  mid  end\n"
        );
        let expected_cursor = out.text.find("Start ").unwrap() + "Start ".len();
        assert_eq!(out.cursor, Some(expected_cursor));
    }

    #[test]
    fn render_template_works_on_arbitrary_text_files_and_edge_cases() {
        // Non-markdown (Typst/LaTeX/JSON/code) with triple braces, newlines, empty braces, and prompt fallback to {{name}}.
        let src = "{\n  \"title\": \"{{title}}\",\n  \"tex\": \"\\\\textbf{{{title}}}\",\n  \"prompted\": \"{{?owner:Ray}} / {{owner}}\",\n  \"empty\": \"{{}} {{?:bad}} {{unclosed\n}\n";
        let mut prompts = HashMap::new();
        prompts.insert("owner".into(), "Bob".into());
        let out = render_template(src, &sample_ctx(), &prompts, |_| None);
        assert_eq!(
            out.text,
            "{\n  \"title\": \"Project Plan\",\n  \"tex\": \"\\\\textbf{Project Plan}\",\n  \"prompted\": \"Bob / Bob\",\n  \"empty\": \"{{}} {{?:bad}} {{unclosed\n}\n"
        );
        assert_eq!(out.cursor, None);
    }
}
