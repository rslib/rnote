//! Changes of the theme: one write for each, and the way back.

use gpui_kit::{ClipboardItem, Context, SharedString, Window};
use rnote_client::script::ConfigScope;
use rnote_client::script::config_edit::{self, Change};
use rnote_client::script::theme::{
    BASES, Color, ColorName, FontName, Part, SAME, SYSTEM, Source, ThemeValues, readable,
};
use rnote_core::Hash;
use serde_json::Value;

use super::super::SettingsView;
use super::super::files::{Edit, EditKind};
use super::ColorField;

pub(super) const SAVED: &str = "Saved";
const COPIED: &str = "Copied. Paste it in rnote or send it to a friend.";
const NO_CODE: &str = "// Nothing changed: rnote's own look.";
const WRONG_COLOR: &str = "Use a code such as #1b6ca8";
/// The most names that the note after a paste has.
const MOST_NAMES: usize = 5;
const LONGEST_NAME: usize = 40;

/// What a file said before a change.
pub struct Undo {
    pub scope: ConfigScope,
    pub changes: Vec<Change>,
    /// `None` when there was no file.
    pub before: Option<Before>,
}

/// The whole text before a change, with its comments and its blank lines.
pub struct Before {
    text: String,
    /// Of the text that the change left.
    after: Hash,
}

impl Before {
    pub fn new(text: &str, after: &str) -> Self {
        Self {
            text: text.into(),
            after: rnote_core::hash(after.as_bytes()),
        }
    }

    /// The text, while the file with the hash `now` still has what the change left.
    pub fn text(&self, now: Option<Hash>) -> Option<&str> {
        (now == Some(self.after)).then_some(&self.text)
    }
}

impl Undo {
    /// What brings back the text of `file` after `changes`.
    pub fn new(
        scope: ConfigScope,
        file: &config_edit::Config,
        changes: &[Change],
        before: Option<Before>,
    ) -> Self {
        let said = |(path, _): &Change| {
            let value = match file.get(path) {
                config_edit::Current::Plain { value, .. } => Some(value),
                _ => None,
            };
            (path.clone(), value)
        };
        let mut changes: Vec<Change> = changes.iter().map(said).collect();
        in_order(&mut changes);
        Self {
            scope,
            changes,
            before,
        }
    }
}

/// New values go first, so the call keeps its place in the text.
fn in_order(changes: &mut [Change]) {
    changes.sort_by_key(|(_, value)| value.is_none());
}

/// A name that fits in a note.
fn short(name: &str) -> String {
    match name.char_indices().nth(LONGEST_NAME) {
        Some((end, _)) => format!("{}...", &name[..end]),
        None => name.to_string(),
    }
}

/// `#1b6ca8`, `1b6ca8` or `#16a`.
fn parse_color(text: &str) -> Option<Color> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() == 3 && digits.is_ascii() {
        let twice: String = digits.chars().flat_map(|c| [c, c]).collect();
        return Color::parse(&twice);
    }
    Color::parse(digits)
}

impl SettingsView {
    /// Queues one write of `changes`.
    pub(in super::super) fn change_theme(
        &mut self,
        mut changes: Vec<Change>,
        said: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look.stop_look();
        if changes.is_empty() {
            return self.show(window, cx);
        }
        in_order(&mut changes);
        let scope = self.scope;
        let waits = self.edits.len() > 1;
        let last = self.edits.back_mut().filter(|last| {
            let paths = |all: &[Change]| all.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
            waits
                && last.scope == scope
                && matches!(last.kind, EditKind::Theme { .. })
                && paths(&last.changes) == paths(&changes)
        });
        // Fast key presses on one slider give one more write and not one for each.
        if let Some(last) = last {
            last.changes = changes;
            return self.show(window, cx);
        }
        let kind = EditKind::Theme {
            said,
            undo: None,
            offer: None,
        };
        self.push_edit(
            Edit {
                scope,
                changes,
                kind,
                script: self.script(cx),
            },
            window,
            cx,
        );
    }

    /// The value of `part` with no line for it in the file of the scope.
    fn value_below(&self, part: Part) -> Value {
        self.theme(Some(part)).values.shown(part)
    }

    /// Writes `value`, or takes the line out when the value is there without it.
    pub(in super::super) fn set_part(
        &mut self,
        part: Part,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_own = self.look.now.source(part) == Source::Own;
        let value = (value != self.value_below(part)).then_some(value);
        let changes = match (is_own, &value) {
            (false, None) => Vec::new(),
            _ => vec![(part.path(), value)],
        };
        self.change_theme(changes, SAVED.into(), window, cx);
    }

    pub(super) fn reset_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_part(part, window, cx);
        self.change_theme(vec![(part.path(), None)], SAVED.into(), window, cx);
    }

    /// The parts that the file of the scope sets with plain values.
    fn own_parts(&self) -> impl Iterator<Item = Part> {
        let own = self.look.now.sources.iter();
        own.filter(|(_, source)| *source == Source::Own)
            .map(|(part, _)| *part)
    }

    /// The line for `base`, which a vault also needs to drop the colors of all vaults.
    fn base_change(&self, base: &str) -> Option<Change> {
        let has_colors_below = self.scope == ConfigScope::Vault
            && Part::all()
                .filter(|part| matches!(part, Part::Color { .. }))
                .any(|part| {
                    let said = self.current(ConfigScope::Global, &part.path());
                    said != Some(config_edit::Current::Unset)
                });
        let is_there = self.value_below(Part::Base) == base && !has_colors_below;
        let is_own = self.look.now.source(Part::Base) == Source::Own;
        match (is_there, is_own) {
            (true, false) => None,
            (true, true) => Some((Part::Base.path(), None)),
            (false, _) => Some((Part::Base.path(), Some(base.into()))),
        }
    }

    /// Starts from `base` with none of the own colors of the scope.
    pub(super) fn pick_base(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let colors = self
            .own_parts()
            .filter(|part| matches!(part, Part::Color { .. }));
        let colors = colors.map(|part| (part.path(), None));
        let changes = self.base_change(BASES[at].name).into_iter().chain(colors);
        let changes: Vec<Change> = changes.collect();
        self.look.wrong.clear();
        self.change_theme(changes, SAVED.into(), window, cx);
    }

    pub(super) fn pick_mode(
        &mut self,
        mode: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_colors(window, cx);
        self.look.wrong.clear();
        self.look.dark = match mode {
            "system" => cx.global::<crate::theme::Look>().dark_window,
            mode => mode == "dark",
        };
        self.set_part(Part::Mode, mode.into(), window, cx);
    }

    pub(super) fn fix_color(
        &mut self,
        name: ColorName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dark = self.look.dark;
        let colors = self.look.now.values.colors(dark);
        let page = colors[ColorName::Page as usize];
        let color = readable(name, colors[name as usize], page);
        let part = Part::Color { dark, name };
        self.focus_part(part, window, cx);
        self.set_part(part, color.hex().into(), window, cx);
    }

    /// Takes the text of the field of `name`, or says in the row that it is no color.
    pub(super) fn commit_color(
        &mut self,
        name: ColorName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The picker writes its colors itself.
        if self.look.popup.is_some() {
            return;
        }
        let Some(ColorField { input, shown, .. }) = self.look.color_field(name) else {
            return;
        };
        let (input, typed) = (input.clone(), input.read(cx).value());
        let color = parse_color(&typed);
        let is_same = typed.as_str() == shown;
        let was_wrong = self.look.wrong.contains(&name);
        if is_same && !was_wrong {
            return;
        }
        self.look.wrong.retain(|n| *n != name);
        let part = Part::Color {
            dark: self.look.dark,
            name,
        };
        match color {
            Some(color) => {
                let color = color.hex();
                input.update(cx, |input, cx| input.set_value(color.clone(), window, cx));
                if self
                    .look
                    .color_field(name)
                    .is_some_and(|f| f.shown == color)
                {
                    return self.show(window, cx);
                }
                self.set_part(part, color.into(), window, cx);
            }
            None => {
                self.look.wrong.push(name);
                self.show(window, cx);
            }
        }
    }

    pub(super) fn wrong_color(&self, name: ColorName) -> Option<&'static str> {
        self.look.wrong.contains(&name).then_some(WRONG_COLOR)
    }

    /// Takes the typed colors before the page changes. A wrong one stops a close once.
    pub(in super::super) fn commit_colors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popup(window, cx);
        let Some(controls) = &self.look.controls else {
            return;
        };
        // A move that has no end yet must not land in another scope.
        for (_, slider) in &controls.sliders {
            if slider.read(cx).is_moving() {
                self.look.trying = None;
                slider.update(cx, |slider, cx| slider.cancel(cx));
            }
        }
        let names: Vec<ColorName> = controls.colors.iter().map(|field| field.name).collect();
        for name in names {
            let was_wrong = self.look.wrong.contains(&name);
            self.commit_color(name, window, cx);
            if !self.look.wrong.contains(&name) {
                continue;
            }
            if was_wrong {
                self.look.wrong.retain(|n| *n != name);
                self.show(window, cx);
            } else {
                self.failed = true;
            }
        }
    }

    /// The name that the button of `font` has.
    pub(super) fn font_label(&self, font: FontName) -> String {
        let name = self.look.now.values.font(font);
        name.unwrap_or(font.default_name()).to_string()
    }

    /// What the config gets for a name of the list.
    pub fn font_value(&self, font: FontName, picked: &str) -> Value {
        // No name says "as the text", so a vault names the font of the text over the heading
        // font of all vaults.
        if picked == SAME && self.value_below(Part::Font(font)) != SAME {
            let text = self.look.now.values.font(FontName::Text);
            return text.unwrap_or(SYSTEM).into();
        }
        picked.into()
    }

    /// The code of the values that show.
    pub fn shown_code(&self) -> SharedString {
        let code = self.look.now.values.code();
        code.map_or(SharedString::new_static(NO_CODE), Into::into)
    }

    pub(super) fn copy_theme(&mut self, cx: &mut Context<Self>) {
        let own_look = || format!("yield* theme({{ base: \"{}\" }});", BASES[0].name);
        let code = self.look.now.values.code().unwrap_or_else(own_look);
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.say(COPIED.into(), false, cx);
    }

    /// Takes the theme in the clipboard in place of the own one of the scope.
    pub(super) fn paste_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let pasted = match ThemeValues::read_code(&text.unwrap_or_default()) {
            Ok(pasted) => pasted,
            Err(why) => {
                let how =
                    "Copy a text such as yield* theme({ base: \"Forest\" }); and try it again.";
                return self.say(format!("{why} {how}"), true, cx);
            }
        };
        let base = pasted.values.iter().find(|(part, _)| *part == Part::Base);
        let base = base.and_then(|(_, name)| name.as_str());
        let by_code = |part: &Part| self.look.now.is_by_code(*part);
        let mut left_out = pasted.left_out.clone();
        let mut changes: Vec<Change> = Vec::new();
        for (part, value) in &pasted.values {
            match by_code(part) {
                true => left_out.push(part.field()),
                false if *part == Part::Base => {}
                false => changes.push((part.path(), Some(value.clone()))),
            }
        }
        if !by_code(&Part::Base) {
            changes.extend(self.base_change(base.unwrap_or(BASES[0].name)));
        }
        let is_new = |part: &Part| !pasted.values.iter().any(|(p, _)| p == part);
        let old = self
            .own_parts()
            .filter(|part| is_new(part) && !matches!(part, Part::Mode | Part::Base));
        let old: Vec<Change> = old.map(|part| (part.path(), None)).collect();
        changes.extend(old);
        let is_said = |(path, value): &Change| match value {
            Some(value) => !matches!(
                self.current(self.scope, path),
                Some(config_edit::Current::Plain { value: now, .. }) if now == *value
            ),
            None => true,
        };
        changes.retain(is_said);
        let done = match changes.is_empty() {
            true => "This theme is on",
            false => SAVED,
        };
        let said = match &left_out[..] {
            [] => done.to_string(),
            names => {
                let more = names.len().saturating_sub(MOST_NAMES);
                let names: Vec<String> = names[..names.len() - more]
                    .iter()
                    .map(|name| short(name))
                    .collect();
                let names = names.join(", ");
                let more = match more {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                format!("{done}. Left out: {names}{more}")
            }
        };
        self.look.wrong.clear();
        if changes.is_empty() {
            return self.say(said, false, cx);
        }
        self.change_theme(changes, said, window, cx);
    }

    pub(super) fn reset_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.own_parts().map(|part| (part.path(), None)).collect();
        self.look.wrong.clear();
        self.change_theme(own, SAVED.into(), window, cx);
    }

    /// Goes back one change of the theme, after the changes that still wait.
    pub(in super::super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_undo() {
            return;
        }
        self.look.wrong.clear();
        let edit = Edit {
            scope: self.scope,
            changes: Vec::new(),
            kind: EditKind::Undo(None),
            script: self.script(cx),
        };
        self.push_edit(edit, window, cx);
    }

    /// Fills an undo that is next with the changes that it takes back.
    pub(in super::super) fn fill_undo(&mut self) {
        let Some(edit) = self.edits.front_mut() else {
            return;
        };
        if let EditKind::Undo(before) = &mut edit.kind
            && edit.changes.is_empty()
            && let Some(undo) = self.look.undo.pop()
        {
            (edit.scope, edit.changes, *before) = (undo.scope, undo.changes, undo.before);
        }
    }

    pub(in super::super) fn can_undo(&self) -> bool {
        let waits = |e: &Edit| matches!(e.kind, EditKind::Theme { .. });
        !self.look.undo.is_empty() || self.edits.iter().any(waits)
    }

    /// Someone else changed the file of `scope`, so what it said before is no step back.
    pub(in super::super) fn forget_undo(&mut self, scope: ConfigScope) {
        self.look.undo.retain(|undo| undo.scope != scope);
    }

    pub(in super::super) fn keep_undo(&mut self, undo: Undo) {
        self.look.undo.push(undo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_has_three_or_six_digits() {
        for (text, color) in [
            ("#1b6ca8", Some(0x1B_6CA8)),
            (" 1B6CA8 ", Some(0x1B_6CA8)),
            ("#16a", Some(0x11_66AA)),
            ("#12", None),
            ("#1234567", None),
            ("red", None),
            ("#ggg", None),
            ("", None),
        ] {
            assert_eq!(parse_color(text), color.map(Color), "{text:?}");
        }
    }
}
