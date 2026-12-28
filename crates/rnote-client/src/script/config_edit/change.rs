//! Works out the edits for one changed setting.

use super::file::*;
use super::*;

impl<'a> File<'a> {
    /// The calls of the setting, when an edit can know what each of them does. Gives also the
    /// place of the import.
    fn calls_of(&self, setting: Setting) -> Result<(Vec<&Site<'a>>, Option<usize>), Refused> {
        self.body()?;
        if let Some(why) = self.trouble(setting) {
            return refuse(why);
        }
        let name = setting.name();
        let sites = self.sites.iter().filter(|s| s.name == name).collect();
        Ok((sites, self.imported(name)))
    }

    fn by_code<T>(&self, path: &Path, at: usize) -> Result<T, Refused> {
        let line = self.line(at);
        refuse(format!(
            "Line {line} sets `{}` with code, so change it there.",
            path.text
        ))
    }

    fn by_function<T>(&self, path: &Path, site: &Site) -> Result<T, Refused> {
        let line = self.line(site.first);
        refuse(format!(
            "The function in line {line} decides about `{}`, so change it there.",
            path.text
        ))
    }

    pub(super) fn set(&self, path: &Path, value: &Value) -> Result<Vec<Edit>, Refused> {
        if path.setting == Setting::Encryption && path.fields.is_empty() && !value.is_object() {
            return refuse("`encryption` in config.ts needs an object, such as `{}`.");
        }
        let (mut sites, imported) = self.calls_of(path.setting)?;
        if !path.setting.merges() {
            sites.drain(..sites.len().saturating_sub(1));
        }
        let fields = &path.fields[..];
        let has = |site: &&Site| matches!(site.look(fields), Look::Found(_));
        let takes = |site: &&Site| {
            site.object().is_some() || path.setting == Setting::Encryption && site.has_no_args()
        };
        let holder = sites.iter().rposition(has);
        let target = holder.or_else(|| sites.iter().rposition(takes));
        for (i, site) in sites.iter().enumerate() {
            if site.is_function() {
                let is_off = target.is_some_and(|t| i < t);
                if !is_off && (target.is_some() || path.setting != Setting::Theme) {
                    return self.by_function(path, site);
                }
            } else if let Look::Code(at) = site.look(fields)
                && holder.is_none_or(|h| i > h)
            {
                return self.by_code(path, at);
            }
        }
        let text = literal(value);
        let Some(site) = target.map(|t| sites[t]) else {
            let arg = match path.setting {
                Setting::Encryption if fields.is_empty() && text == "{}" => String::new(),
                _ => wrapped(fields, &text),
            };
            let mut edits = vec![self.add_call(&format!("yield* {}({arg})", path.setting.name()))?];
            if imported.is_none() {
                edits.extend(self.add_import(path.setting.name()));
            }
            return Ok(edits);
        };
        if let Look::Found(node) = site.look(fields) {
            return Ok(vec![(self.span(node.first, node.end), text)]);
        }
        if fields.is_empty() && text == "{}" {
            return Ok(Vec::new());
        }
        let Some(mut object) = site.object() else {
            let at = self.tokens[site.open].end;
            return Ok(vec![(at..at, wrapped(fields, &text))]);
        };
        let mut rest = fields;
        while let ([field, inner @ ..], Kind::Object(props)) = (rest, &object.kind) {
            let Some(prop) = props.iter().find(|p| p.key == *field) else {
                break;
            };
            (object, rest) = (&prop.node, inner);
        }
        let Kind::Object(props) = &object.kind else {
            return self.by_code(path, object.first);
        };
        let last = props.last().map(|p| (p.first, p.node.last));
        let text = property(rest[0], &wrapped(&rest[1..], &text));
        Ok(self.add_item(object.first, last, &text))
    }

    pub(super) fn unset(&self, path: &Path) -> Result<Vec<Edit>, Refused> {
        let (mut sites, _) = self.calls_of(path.setting)?;
        let fields = &path.fields[..];
        if path.setting == Setting::Encryption && !fields.is_empty() {
            sites.drain(..sites.len().saturating_sub(1));
        }
        let holder = sites
            .iter()
            .rposition(|site| matches!(site.look(fields), Look::Found(_)));
        for (i, site) in sites.iter().enumerate() {
            if site.is_function() {
                if path.setting != Setting::Theme || holder.is_some_and(|h| i > h) {
                    return self.by_function(path, site);
                }
            } else if let Look::Code(at) = site.look(fields) {
                return self.by_code(path, at);
            }
        }
        let mut edits = Vec::new();
        for site in sites {
            let object = match (fields, site.object()) {
                ([], _) => {
                    edits.push(self.remove_call(site));
                    continue;
                }
                (_, Some(object)) => object,
                _ => continue,
            };
            if !matches!(object.look(fields), Look::Found(_)) {
                continue;
            }
            if self.remove_field(object, fields, &mut edits) {
                edits.push(match path.setting {
                    Setting::Encryption => (self.inside(site), String::new()),
                    _ => self.remove_call(site),
                });
            }
        }
        for (range, replacement) in &mut edits {
            let first = self.all.partition_point(|t| t.start < range.start);
            let removed = &self.src[range.clone()];
            let whole = self.starts_line(range.start) && removed.ends_with(['\n', '\r']);
            for token in self.all[first..].iter().take_while(|t| t.start < range.end) {
                if !matches!(token.kind, TokKind::LineComment | TokKind::BlockComment) {
                    continue;
                }
                if whole {
                    replacement.push_str(self.indent(range.start));
                }
                replacement.push_str(token.text(self.src));
                if whole || token.kind == TokKind::LineComment {
                    replacement.push_str(self.line_end(token.start));
                }
            }
        }
        Ok(edits)
    }

    /// Removes the field from `object`. True when nothing is left in it, and then the caller
    /// removes the object itself.
    fn remove_field(&self, object: &Node, fields: &[&str], edits: &mut Vec<Edit>) -> bool {
        let (Kind::Object(props), [field, rest @ ..]) = (&object.kind, fields) else {
            return false;
        };
        let Some(at) = props.iter().position(|p| p.key == *field) else {
            return false;
        };
        let prop = &props[at];
        if !rest.is_empty() && !self.remove_field(&prop.node, rest, edits) {
            return false;
        }
        if props.len() == 1 {
            return true;
        }
        let (start, end) = (
            self.tokens[prop.first].start,
            self.tokens[prop.node.last].end,
        );
        let comma = self
            .is(prop.node.last + 1, ",")
            .then_some(prop.node.last + 1);
        let after = comma.map_or(end, |c| self.tokens[c].end);
        if self.starts_line(start) {
            match comma.map(|c| self.tokens[c].start) {
                // A comment before the comma stays.
                Some(comma) if comma > end => {
                    edits.push((start..end, String::new()));
                    edits.push((comma..after, String::new()));
                }
                _ => edits.push((self.whole_line(start..after), String::new())),
            }
            return false;
        }
        if at + 1 < props.len() {
            let gap = comma.map_or(end, |c| self.tokens[c].start);
            edits.push((start..end, String::new()));
            edits.push((gap..self.skip_blank(after), String::new()));
            return false;
        }
        // The comma before the last field goes with it.
        let before = &self.tokens[prop.first - 1];
        if comma.is_none() {
            edits.push((before.start..before.end, String::new()));
        }
        let from = self.src[before.end..start]
            .trim_end_matches([' ', '\t'])
            .len();
        edits.push((before.end + from..after, String::new()));
        false
    }

    pub(super) fn remove_call(&self, site: &Site) -> Edit {
        let has_end = self.is(site.close + 1, ";");
        let last = site.close + usize::from(has_end);
        let span = self.span(site.first, last);
        // Without the `;` a next line such as `(a)()` goes on with the line before.
        let goes_on = has_end
            && self.parent[site.first] != site.first - 1
            && !self.is(last + 1, "}")
            && !matches!(
                self.kind(last + 1),
                Some(TokKind::Ident | TokKind::String | TokKind::Number)
            );
        if goes_on {
            return (span, ";".into());
        }
        if self.starts_line(span.start) {
            return (self.whole_line(span), String::new());
        }
        (span.start..self.skip_blank(span.end), String::new())
    }

    pub(super) fn span(&self, first: usize, last: usize) -> Range<usize> {
        self.tokens[first].start..self.tokens[last].end
    }

    /// What is between the brackets of the call.
    pub(super) fn inside(&self, site: &Site) -> Range<usize> {
        self.tokens[site.open].end..self.tokens[site.close].start
    }

    fn line_start(&self, at: usize) -> usize {
        let start = self.src[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1);
        if start == 0 && self.src.starts_with(BOM) {
            return BOM.len_utf8().min(at);
        }
        start
    }

    pub(super) fn starts_line(&self, at: usize) -> bool {
        self.src[self.line_start(at)..at]
            .trim_matches([' ', '\t'])
            .is_empty()
    }

    pub(super) fn skip_blank(&self, at: usize) -> usize {
        let rest = &self.src[at..];
        self.src.len() - rest.trim_start_matches([' ', '\t']).len()
    }

    /// `span` with the spaces after it, and with its line end when nothing else is on its lines.
    pub(super) fn whole_line(&self, span: Range<usize>) -> Range<usize> {
        let end = self.skip_blank(span.end);
        let rest = &self.src[end..];
        let line_end = ["\r\n", "\n", "\r"]
            .into_iter()
            .find(|e| rest.starts_with(e));
        match line_end {
            Some(line_end) => self.line_start(span.start)..end + line_end.len(),
            None => span.start..end,
        }
    }

    /// The line end that the text near `at` uses.
    pub(super) fn line_end(&self, at: usize) -> &'static str {
        let (before, after) = self.src.split_at(at);
        let near = before.rfind('\n').or_else(|| Some(at + after.find('\n')?));
        match near {
            Some(i) if self.src[..i].ends_with('\r') => "\r\n",
            Some(_) => "\n",
            None if self.src.contains('\r') => "\r",
            None => "\n",
        }
    }

    /// The end of the comments that follow `at` on its line, or `at` when code follows.
    fn after_comments(&self, at: usize) -> usize {
        let from = self.all.partition_point(|t| t.start < at);
        let mut end = at;
        for token in &self.all[from..] {
            match token.kind {
                TokKind::Whitespace => {}
                TokKind::LineComment => end = token.end,
                TokKind::BlockComment if !has_line_end(token.text(self.src)) => end = token.end,
                TokKind::Newline | TokKind::BlockComment => return end,
                _ => return at,
            }
        }
        end
    }

    /// Adds `text` as the last item in the brackets at `open`, whose last item is `last`.
    fn add_item(&self, open: usize, last: Option<(usize, usize)>, text: &str) -> Vec<Edit> {
        let insert = |at: usize, text: String| (at..at, text);
        let Some((first, last)) = last else {
            let at = self.tokens[open].end;
            let tight = !self.src[at..].starts_with(char::is_whitespace);
            let end = if tight { " " } else { "" };
            return vec![insert(at, format!(" {text}{end}"))];
        };
        let end = self.tokens[last].end;
        let comma = self.is(last + 1, ",").then(|| self.tokens[last + 1].end);
        let start = self.tokens[first].start;
        if !self.starts_line(start) {
            return vec![match comma {
                Some(at) => insert(at, format!(" {text},")),
                None => insert(end, format!(", {text}")),
            }];
        }
        let (line_end, indent) = (self.line_end(start), self.indent(start));
        let at = self.after_comments(comma.unwrap_or(end));
        let mark = if comma.is_some() { "," } else { "" };
        let line = insert(at, format!("{line_end}{indent}{text}{mark}"));
        match comma {
            Some(_) => vec![line],
            None => vec![insert(end, ",".into()), line],
        }
    }

    /// Adds `call` as the last statement of the body.
    pub(super) fn add_call(&self, call: &str) -> Result<Edit, Refused> {
        let (open, close) = self.body()?;
        let end = self.tokens[close].start;
        let is_empty = open + 1 == close;
        let has_end = is_empty || matches!(self.text(close - 1), ";" | "}");
        let mark = if has_end { ";" } else { "" };
        let line_end = self.line_end(end);
        let unit = if self.src.contains("\n\t") {
            "\t"
        } else {
            "  "
        };
        if self.starts_line(end) {
            let at = self.line_start(end);
            let mut first = close - 1;
            while first > open && !(self.parent[first] == open && self.starts_a_line(first)) {
                first -= 1;
            }
            let above = self.src[self.tokens[open].end..at].trim_end();
            let above = self.tokens[open].end + above.len();
            let indent = if first > open {
                self.indent(self.tokens[first].start).to_string()
            } else if self.line_start(above) > self.tokens[open].end {
                self.indent(above).to_string()
            } else {
                format!("{}{unit}", self.indent(end))
            };
            return Ok((at..at, format!("{indent}{call}{mark}{line_end}")));
        }
        if is_empty {
            let from = self.tokens[open].end;
            let blank = self.src[from..end].trim().is_empty();
            let outer = self.indent(from);
            let text = format!("{line_end}{outer}{unit}{call};{line_end}{outer}");
            return Ok((if blank { from } else { end }..end, text));
        }
        let last = self.tokens[close - 1].end;
        let gap = if self.is(close - 1, ";") { "" } else { ";" };
        Ok((last..last, format!("{gap} {call}{mark}")))
    }

    /// True for a word that is the first token of its line.
    fn starts_a_line(&self, i: usize) -> bool {
        self.is_word(i) && self.starts_line(self.tokens[i].start)
    }

    /// The spaces at the start of the line of `at`.
    pub(super) fn indent(&self, at: usize) -> &'a str {
        let line = &self.src[self.line_start(at)..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }

    /// Imports `name` from "rnote", in the list that is there or in a new line.
    pub(super) fn add_import(&self, name: &str) -> Vec<Edit> {
        let mut lists = self.imports.iter().filter(|i| i.of_rnote);
        let list = lists.find_map(|i| Some((i.names?, &i.specs)));
        if let Some((open, specs)) = list {
            let small = |s: &str| s.to_ascii_lowercase();
            let sorted = specs.is_sorted_by(|a, b| a.name <= b.name);
            let any_case = specs.is_sorted_by(|a, b| small(a.name) <= small(b.name));
            let next = specs.iter().find(|s| match (sorted, any_case) {
                (_, true) => small(s.name) > small(name),
                (true, _) => s.name > name,
                _ => false,
            });
            let Some(next) = next else {
                let last = specs.last().map(|s| (s.first, s.last));
                return self.add_item(open, last, name);
            };
            let at = self.tokens[next.first].start;
            let gap = if self.starts_line(at) {
                format!("{}{}", self.line_end(at), self.indent(at))
            } else {
                " ".into()
            };
            return vec![(at..at, format!("{name},{gap}"))];
        }
        vec![self.add_import_line(&format!("import {{ {name} }} from \"{MODULE}\""))]
    }

    /// Adds the import `line` after the others.
    pub(super) fn add_import_line(&self, line: &str) -> Edit {
        let Some(last) = self.imports.last().map(|i| i.last) else {
            let at = self.tokens.first().map_or(self.src.len(), |t| t.start);
            return (at..at, format!("{line};{}", self.line_end(at)));
        };
        let end = self.tokens[last].end;
        let mark = if self.is(last, ";") { ";" } else { "" };
        let at = self.after_comments(end);
        (at..at, format!("{}{line}{mark}", self.line_end(end)))
    }

    /// Where the first comment in `span` starts.
    pub(super) fn comment_in(&self, span: Range<usize>) -> Option<usize> {
        let first = self.all.partition_point(|t| t.start < span.start);
        let mut inside = self.all[first..].iter().take_while(|t| t.start < span.end);
        let first = inside.find(|t| matches!(t.kind, TokKind::LineComment | TokKind::BlockComment));
        first.map(|t| t.start)
    }
}
