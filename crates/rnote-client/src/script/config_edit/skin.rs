//! The skin of a `config.ts`, and the skins that a file makes.

use super::file::{File, Import, Kind, Node, Site};
use super::*;

/// The path of the skin in [`Config::get`] and [`change`]. Its value has the `name` that the
/// file of the skin exports, `from` where, and the `options` of the call.
pub const SKIN: &str = "skin";
/// The module of the skins that come with rnote.
pub const BUILT_IN: &str = "rnote/skins";
/// Starts the modules of the skins of a user.
pub const FOLDER: &str = "./skins/";
/// The field of a new value of [`SKIN`] that says how many calls come before it.
pub const PLACE: &str = "at";

/// What a file can use a skin as.
pub(super) struct SkinName<'a> {
    /// The place of the own name of the file for it.
    pub(super) at: usize,
    name: &'a str,
    from: String,
}

/// A skin that a file exports.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// The name in the code.
    pub name: String,
    /// The name for a person.
    pub title: String,
    pub options: Vec<(String, Choice)>,
}

/// What an option of a skin can be.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// The first one is the default.
    Texts(Vec<String>),
    Switch(bool),
}

/// The name that a module of skins has in a value of [`SKIN`].
fn module(module: &str) -> Option<String> {
    if module == BUILT_IN {
        return Some(module.into());
    }
    module
        .strip_prefix(FOLDER)
        .filter(|rest| !rest.is_empty())?;
    let ends = [".ts", ".mts", ".js", ".mjs"];
    let short = ends.iter().find_map(|end| module.strip_suffix(end));
    Some(short.unwrap_or(module).into())
}

fn is_name(text: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$');
    text.chars().all(is_word) && !text.starts_with(|c: char| c.is_ascii_digit())
}

/// The value of [`SKIN`] in its parts.
struct Want {
    name: String,
    from: String,
    options: Value,
    place: Option<usize>,
}

impl Want {
    fn read(value: &Value) -> Result<Self, Refused> {
        let text = |field: &str| value[field].as_str().unwrap_or_default().to_string();
        let (name, from) = (text("name"), text("from"));
        let is_known = module(&from).as_deref() == Some(&from);
        let options = value.get("options").cloned().unwrap_or_default();
        let is_plain = |v: &Value| v.is_boolean() || v.is_string();
        let is_good = options
            .as_object()
            .is_some_and(|o| o.values().all(is_plain));
        if name.is_empty() || !is_name(&name) || !is_known || !is_good {
            return refuse("This is no skin that rnote can put in config.ts.");
        }
        Ok(Self {
            name,
            from,
            options,
            place: value[PLACE].as_u64().map(|n| n as usize),
        })
    }

    fn value(&self) -> Value {
        serde_json::json!({ "name": self.name, "from": self.from, "options": self.options })
    }

    fn call(&self, local: &str) -> String {
        match self.options.as_object() {
            Some(options) if !options.is_empty() => format!("{local}({})", literal(&self.options)),
            _ => format!("{local}()"),
        }
    }
}

impl<'a> File<'a> {
    pub(super) fn add_skins(&mut self, import: &Import<'a>) {
        let Some(from) = module(&import.module) else {
            return;
        };
        for spec in import.specs.iter().filter(|spec| !spec.is_type) {
            let skin = SkinName {
                at: spec.last,
                name: spec.name,
                from: from.clone(),
            };
            self.skins.insert(spec.local, skin);
        }
    }

    /// The only skin of the file, or the line of the code that decides about it.
    fn skin_site(&self) -> Result<Option<(usize, Value)>, usize> {
        for import in &self.imports {
            let has_other = import.names != Some(import.first + 1);
            if module(&import.module).is_some() && !import.is_type && has_other {
                return Err(self.line(import.first));
            }
        }
        let mut names: Vec<_> = self.skins.iter().collect();
        names.sort_by_key(|(_, skin)| skin.at);
        for (local, _) in &names {
            let uses = self.uses(local);
            if let Some(i) = uses.other.or(uses.nested.first().copied()) {
                return Err(self.line(i));
            }
        }
        let is_skin = |(_, site): &(usize, &Site)| self.skins.contains_key(site.name);
        let mut sites = self.sites.iter().enumerate().filter(is_skin);
        let Some((place, site)) = sites.next() else {
            return Ok(None);
        };
        if let Some((_, second)) = sites.next() {
            return Err(self.line(second.first));
        }
        let options = match site.args.as_deref() {
            Some([]) => Some(Value::Object(Map::new())),
            Some([one]) => one.value().filter(Value::is_object),
            _ => None,
        };
        let options = options.ok_or_else(|| self.line(site.first))?;
        let skin = &self.skins[site.name];
        let value = serde_json::json!({ "name": skin.name, "from": skin.from, "options": options });
        Ok(Some((place, value)))
    }

    /// The skin and the number of calls before it.
    pub(super) fn skin(&self) -> (Current, usize) {
        match self.skin_site() {
            Ok(None) => (Current::Unset, 0),
            Ok(Some((place, value))) => {
                let line = self.line(self.sites[place].first);
                (Current::Plain { value, line }, place)
            }
            Err(line) => (Current::Code { line }, 0),
        }
    }

    /// The edits that make `want` the only skin of the file, or that take the skin out.
    fn put_skin(&self, want: Option<&Want>) -> Result<Vec<Edit>, Refused> {
        self.body()?;
        let site = match self.skin_site() {
            Ok(found) => found.map(|(place, _)| &self.sites[place]),
            Err(line) => {
                return refuse(format!(
                    "Line {line} sets the skin with code, so change it there."
                ));
            }
        };
        if let Some(site) = site
            && self.has_comment(self.inside(site))
        {
            let line = self.line(site.first);
            return refuse(format!(
                "The skin in line {line} has a comment between its brackets, so change it there."
            ));
        }
        let Some(want) = want else {
            return Ok(match site {
                Some(site) => {
                    let mut edits = self.drop_import(site.name);
                    edits.push(self.remove_call(site));
                    edits
                }
                None => Vec::new(),
            });
        };
        let mut names = self.skins.iter();
        let same = names.find(|(_, skin)| skin.name == want.name && skin.from == want.from);
        let (local, mut edits) = match same {
            Some((local, _)) => (local.to_string(), Vec::new()),
            None => self.import_skin(want, site),
        };
        let call = want.call(&local);
        let Some(site) = site else {
            let call = format!("yield* {call}");
            let next = want.place.and_then(|place| self.sites.get(place));
            edits.push(match next {
                Some(next) => {
                    let at = self.tokens[next.first].start;
                    let gap = match self.starts_line(at) {
                        true => format!("{}{}", self.line_end(at), self.indent(at)),
                        false => " ".into(),
                    };
                    (at..at, format!("{call};{gap}"))
                }
                None => self.add_call(&call)?,
            });
            return Ok(edits);
        };
        if site.name != local && same.is_some() {
            edits.extend(self.drop_import(site.name));
        }
        edits.push((self.span(site.first + 2, site.close), call));
        Ok(edits)
    }

    /// Imports the skin, in the place of the import that only `old` uses.
    fn import_skin(&self, want: &Want, old: Option<&Site>) -> (String, Vec<Edit>) {
        let old = old.map(|site| (site, self.skins[site.name].at));
        let is_free = |name: &String| {
            let all = self.words.get(name.as_str());
            let mut all = all.into_iter().flatten();
            all.all(|&i| old.is_some_and(|(site, at)| i == at || i == site.first + 2))
        };
        let numbered = (2..).map(|n| format!("{}{n}", want.name));
        let mut names = std::iter::once(want.name.clone()).chain(numbered);
        let local = names.find(is_free).expect("the numbers do not end");
        let spec = match local == want.name {
            true => local.clone(),
            false => format!("{} as {local}", want.name),
        };
        let from = literal(&Value::from(want.from.as_str()));
        let line = format!("import {{ {spec} }} from {from}");
        let holds = |import: &&Import, at| (import.first..=import.last).contains(&at);
        let import = old.and_then(|(_, at)| self.imports.iter().find(|i| holds(i, at)));
        if let Some(import) = import.filter(|import| import.specs.len() == 1) {
            let end = if self.is(import.last, ";") { ";" } else { "" };
            let place = self.span(import.first, import.last);
            return (local, vec![(place, format!("{line}{end}"))]);
        }
        let mut edits = old.map_or(Vec::new(), |(site, _)| self.drop_import(site.name));
        edits.push(self.add_import_line(&line));
        (local, edits)
    }

    /// Takes the import of a skin out.
    fn drop_import(&self, local: &str) -> Vec<Edit> {
        let at = self.skins[local].at;
        let holds = |i: &&Import| (i.first..=i.last).contains(&at);
        let Some(import) = self.imports.iter().find(holds) else {
            return Vec::new();
        };
        if import.specs.len() == 1 {
            let place = self.span(import.first, import.last);
            return vec![(self.whole_line(place), String::new())];
        }
        let Some(spec) = import.specs.iter().find(|spec| spec.last == at) else {
            return Vec::new();
        };
        let place = self.span(spec.first, spec.last);
        if self.is(spec.last + 1, ",") {
            let place = place.start..self.tokens[spec.last + 1].end;
            let place = match self.starts_line(place.start) {
                true => self.whole_line(place),
                false => place.start..self.skip_blank(place.end),
            };
            return vec![(place, String::new())];
        }
        let comma = self.tokens[spec.first - 1].start;
        vec![(comma..place.end, String::new())]
    }

    /// The skins that the file exports, as `export const quiet = skin("Quiet", {...})`.
    fn made(&self) -> Vec<Made> {
        let of_skin = self.imports.iter().filter(|i| i.module == "rnote/skin");
        let mut specs = of_skin.flat_map(|i| &i.specs);
        let maker = specs.find(|spec| spec.name == "skin" && !spec.is_type);
        let Some(maker) = maker.map(|spec| spec.local) else {
            return Vec::new();
        };
        let starts = (0..self.tokens.len()).filter(|&i| {
            self.parent[i] == TOP
                && self.is(i, "export")
                && self.is(i + 1, "const")
                && self.is_word(i + 2)
                && self.is(i + 3, "=")
                && self.is(i + 4, maker)
                && self.is(i + 5, "(")
        });
        let read = |i: usize| {
            let title = decode(self.text(i + 6))?;
            let options = self.is(i + 7, ",") && self.is(i + 8, "{");
            Some(Made {
                name: self.text(i + 2).into(),
                title,
                options: options
                    .then(|| self.options_in(i + 8))
                    .flatten()
                    .unwrap_or_default(),
            })
        };
        starts.filter_map(read).collect()
    }

    /// The `options` of the object at `open`. `None` when code gives them.
    fn options_in(&self, open: usize) -> Option<Vec<(String, Choice)>> {
        let close = self.pair[open];
        let mut i = open + 1;
        while i < close && !(self.is(i, "options") && self.is(i + 1, ":")) {
            while i < close && !self.is(i, ",") {
                i = self.step(i);
            }
            i += 1;
        }
        if i >= close {
            return Some(Vec::new());
        }
        let Node {
            kind: Kind::Object(props),
            ..
        } = self.read_value(i + 2, close, 0)
        else {
            return None;
        };
        let choice = |value: Value| match value {
            Value::Bool(on) => Some(Choice::Switch(on)),
            Value::Array(all) if !all.is_empty() => {
                let texts = all.iter().map(|v| v.as_str().map(String::from));
                Some(Choice::Texts(texts.collect::<Option<_>>()?))
            }
            _ => None,
        };
        let options = props.iter();
        options
            .map(|prop| Some((prop.key.clone(), choice(prop.node.value()?)?)))
            .collect()
    }
}

/// The text of `src` with the skin `value`, or with no skin.
pub(super) fn put(src: &str, value: Option<&Value>) -> Result<String, Refused> {
    let want = value.map(Want::read).transpose()?;
    let file = File::read(src)?;
    let out = apply(src, file.put_skin(want.as_ref())?);
    let (old, new) = (file.config(), read(&out));
    let is_there = match (&want, new.get(SKIN)) {
        (Some(want), Current::Plain { value, .. }) => value == want.value(),
        (None, current) => current == Current::Unset,
        _ => false,
    };
    let others = |of: &Config| {
        let mut all = of.entries();
        all.retain(|(entry, _)| entry != SKIN);
        all
    };
    if new.refused.is_none() && is_there && others(&old) == others(&new) {
        return Ok(out);
    }
    refuse("rnote cannot change the skin in this config.ts safely, so change it in an editor.")
}

/// The skins that the script `src` makes, in the order of the text.
pub fn skins_in(src: &str) -> Vec<Made> {
    File::read(src).map_or(Vec::new(), |file| file.made())
}
