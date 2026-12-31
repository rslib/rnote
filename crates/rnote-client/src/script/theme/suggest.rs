//! A change of the theme that an agent offers. The engine checks it before the owner sees it, and
//! the app checks it again against the files as they are when the owner looks.

use super::*;
use crate::is_hidden_char;
use crate::script::ConfigScope;
use crate::script::config_edit::{Change, Current, change};

const MOST_CHANGES: usize = 64;
const MOST_BYTES: usize = 8 * 1024;
const MOST_ERRORS: usize = 10;
/// The least contrast of the text of rnote itself, under which nobody can read it.
const LEAST_CONTRAST: f64 = 3.0;

/// One value that a suggestion changes, as the settings show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub part: Part,
    pub from: Value,
    pub to: Value,
}

/// A color that is hard to read on its page after a suggestion, with one that is not.
#[derive(Debug, Clone, PartialEq)]
pub struct LowContrast {
    pub part: Part,
    pub contrast: f64,
    pub fix: Color,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggested {
    /// What the file of the vault gets. Nothing in it leaves the theme as it is.
    pub changes: Vec<Change>,
    pub steps: Vec<Step>,
    pub low_contrast: Vec<LowContrast>,
    /// The theme with the changes.
    pub values: ThemeValues,
}

impl Part {
    pub fn of_path(path: &str) -> Option<Part> {
        Part::all().find(|part| part.path() == path)
    }

    /// The window font draws the questions of rnote, so no agent may touch it.
    pub fn can_suggest(self) -> bool {
        self != Part::Font(FontName::Window)
    }
}

/// Fails when `asked` does not fit in one suggestion.
pub fn check_size(asked: &Map<String, Value>) -> Result<(), String> {
    // Ends at the limit, so a huge one costs nothing.
    let mut room = [0; MOST_BYTES];
    let mut is_long = || serde_json::to_writer(room.as_mut_slice(), asked).is_err();
    match asked.len() > MOST_CHANGES || is_long() {
        true => Err(format!(
            "A suggestion has at most {MOST_CHANGES} changes and {MOST_BYTES} bytes."
        )),
        false => Ok(()),
    }
}

/// Checks `asked`, a value or null by path, for the vault whose theme is `now` and whose
/// `config.ts` has `text`. An error has a line for each problem, with no text of a file in it.
/// See [`InUse::read`] for `given` and `said`.
pub fn suggest(
    asked: &Map<String, Value>,
    text: &str,
    now: &InUse,
    given: Option<&ThemeValues>,
    said: impl Fn(ConfigScope, &str) -> Option<Current>,
) -> Result<Suggested, Vec<String>> {
    check_size(asked).map_err(|why| vec![why])?;
    let after = |changes: &[Change]| {
        let mut after = InUse::read(ConfigScope::Vault, None, given, |scope, path| {
            let changed = changes
                .iter()
                .find(|(p, _)| scope == ConfigScope::Vault && p == path);
            match changed {
                Some((_, Some(value))) => Some(Current::Plain {
                    value: value.clone(),
                    line: 0,
                }),
                Some((_, None)) => Some(Current::Unset),
                None => said(scope, path),
            }
        });
        for (part, source) in &now.sources {
            // The files do not name these, so only `now` has the value.
            if matches!(source, Source::Code(_, None)) {
                after.values.put(*part, now.values.get(*part).as_ref()).ok();
            }
        }
        after.values
    };
    let (mut changes, mut errors) = (Vec::new(), Vec::new());
    for (name, value) in asked {
        match checked(name, value, now) {
            Ok(change) => changes.push(change),
            Err(why) => errors.push(format!("{}: {why}", show(&name.as_str().into()))),
        }
    }
    if !errors.is_empty() {
        return Err(first(errors));
    }
    let values = after(&changes);
    without_idle(&mut changes, &values, &after);
    if changes.is_empty() || steps(&now.values, &values, &[]).is_empty() {
        return Err(vec!["The theme has all of these values now.".into()]);
    }
    let steps = steps(&now.values, &values, &changes);
    let errors = unreadable(&now.values, &values);
    if !errors.is_empty() {
        return Err(first(errors));
    }
    // New values go first, so the call keeps its place in the text.
    changes.sort_by_key(|(_, value)| value.is_none());
    if change(text, &changes).is_err() {
        return Err(vec![
            "rnote cannot change the config.ts of this vault, as its code is not one that rnote \
             can edit."
                .into(),
        ]);
    }
    Ok(Suggested {
        low_contrast: low_contrast(&now.values, &values),
        changes,
        steps,
        values,
    })
}

fn first(mut errors: Vec<String>) -> Vec<String> {
    let more = errors.len().saturating_sub(MOST_ERRORS);
    if more > 0 {
        errors.truncate(MOST_ERRORS);
        errors.push(format!("And {more} more."));
    }
    errors
}

/// One change with its value as a config has it.
fn checked(name: &str, value: &Value, now: &InUse) -> Result<Change, String> {
    let Some(part) = Part::of_path(name) else {
        let known = || {
            Part::all()
                .filter(|part| part.can_suggest())
                .map(Part::path)
        };
        let whole = format!("theme.{name}");
        let near = match known().find(|path| *path == whole) {
            Some(path) => format!(" Did you mean {path:?}?"),
            None => nearest(name, known()),
        };
        return Err(format!(
            "Not a name that you can suggest a value for.{near}"
        ));
    };
    if !part.can_suggest() {
        return Err("Only the owner can change it, as it draws the questions of rnote.".into());
    }
    if now.is_by_code(part) {
        return Err("Code of the owner sets it, so rnote cannot change it.".into());
    }
    if value.is_null() {
        return Ok((name.into(), None));
    }
    let mut one = ThemeValues::default();
    one.put(part, Some(value))?;
    if let Part::Font(font) = part {
        let name = one.font(font).unwrap_or_default();
        check_font(name)?;
        if name == SAME {
            return Err("Needs the name of a font, or null for the same font as the text.".into());
        }
    }
    // The mode "system" is the default, which `get` does not give.
    let value = one.get(part).unwrap_or_else(|| value.clone());
    Ok((name.into(), Some(value)))
}

fn check_font(name: &str) -> Result<(), String> {
    let is_path = name.contains(['/', '\\']) || name.starts_with('.');
    match is_path || name.chars().any(is_hidden_char) {
        true => Err("Needs the name of a font, not a path or a text with hidden letters.".into()),
        false => Ok(()),
    }
}

/// Takes out each change that the theme does not need. A value that is there without a line in
/// the file takes the line out.
fn without_idle(
    changes: &mut Vec<Change>,
    want: &ThemeValues,
    after: &impl Fn(&[Change]) -> ThemeValues,
) {
    let mut at = 0;
    while at < changes.len() {
        let change = changes.remove(at);
        if steps(&after(changes), want, &[]).is_empty() {
            continue;
        }
        changes.insert(at, (change.0.clone(), None));
        if !steps(&after(changes), want, &[]).is_empty() {
            changes[at] = change;
        }
        at += 1;
    }
}

/// What differs, without the colors that only follow from another one. Each of `changes` is in it,
/// also one that keeps a color as it is while the others move.
fn steps(before: &ThemeValues, after: &ThemeValues, changes: &[Change]) -> Vec<Step> {
    let is_step = |part: &Part| {
        let is_main = matches!(part, Part::Color { name, .. } if MAIN.contains(name));
        let differs = before.shown(*part) != after.shown(*part)
            && (is_main || before.get(*part) != after.get(*part));
        differs || changes.iter().any(|(path, _)| *path == part.path())
    };
    let step = |part| Step {
        part,
        from: before.shown(part),
        to: after.shown(part),
    };
    Part::all().filter(is_step).map(step).collect()
}

/// The text colors that a suggestion makes so faint that a person can miss a word of rnote.
fn unreadable(before: &ThemeValues, after: &ThemeValues) -> Vec<String> {
    use ColorName::*;
    let mut out = Vec::new();
    for dark in [false, true] {
        let (old, new) = (before.colors(dark), after.colors(dark));
        for name in [Text, Muted, Error, Agent] {
            let contrast = |colors: &[Color; COLOR_COUNT], ground: ColorName| {
                colors[name as usize].contrast(colors[ground as usize])
            };
            let bad = [Page, Sidebar, Popup].into_iter().find(|ground| {
                let now = contrast(&new, *ground);
                now < LEAST_CONTRAST && now < contrast(&old, *ground)
            });
            if let Some(ground) = bad {
                let path = |name| Part::Color { dark, name }.path();
                // Rounded down, as 2.96 must not read as the least.
                let now = (contrast(&new, ground) * 10.).floor() / 10.;
                out.push(format!(
                    "{}: The contrast on {} would be {now:.1}, and {LEAST_CONTRAST} is the least.",
                    path(name),
                    path(ground),
                ));
            }
        }
    }
    out
}

/// The colors that are hard to read on the page and that were not the same before.
fn low_contrast(before: &ThemeValues, after: &ThemeValues) -> Vec<LowContrast> {
    let low = |part| {
        let Part::Color { dark, name } = part else {
            return None;
        };
        let on_page = |values: &ThemeValues| {
            let colors = values.colors(dark);
            (colors[name as usize], colors[ColorName::Page as usize])
        };
        let (color, page) = on_page(after);
        let is_new = (color, page) != on_page(before);
        (is_new && is_hard_to_read(name, color, page)).then(|| LowContrast {
            part,
            contrast: color.contrast(page),
            fix: readable(name, color, page),
        })
    };
    Part::all().filter_map(low).collect()
}

impl ThemeValues {
    /// The value of `part` in use, as the settings show it.
    pub fn shown(&self, part: Part) -> Value {
        match part {
            Part::Mode => self.get(part).unwrap_or_else(|| MODES[0].0.into()),
            Part::Base => self.base().name.into(),
            Part::Color { dark, name } => self.colors(dark)[name as usize].hex().into(),
            Part::Font(name) => self.font(name).unwrap_or(name.default_name()).into(),
            Part::Size(name) => size_value(self.size(name)),
            Part::ListLines => self.get(part).unwrap_or_else(|| LIST_LINES[0].0.into()),
        }
    }
}

#[cfg(test)]
mod tests;
