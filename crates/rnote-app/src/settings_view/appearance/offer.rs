//! The theme that an agent suggests, as a card over the rows. The sample shows it until the
//! owner answers, and the theme of rnote itself changes only after Keep.

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, KeyDownEvent, MouseButton, SharedString, Stateful, Window, div,
    px,
};
use rnote_client::proto::{SettingsOutcome, SettingsSuggestion};
use rnote_client::script::ConfigScope;
use rnote_client::script::config_edit::STARTER;
use rnote_client::script::settings::Page;
use rnote_client::script::theme::{
    Color, InUse, LowContrast, Part, Step, Suggested, ThemeValues, suggest,
};
use serde_json::Value;

use super::super::SettingsView;
use super::super::draw::{boxed, press};
use super::super::files::{ConfigText, Edit, EditKind};
use super::Appearance;
use super::change::SAVED;
use crate::sidebar;
use crate::style::MEDIUM;
use crate::theme::{Skin, fill, tint};
use crate::vault::offer_title;
use crate::workspace::settled;

/// The list of changes scrolls past this height.
const LIST_H: f32 = 116.0;
const DOT: f32 = 12.0;
const GROUP_W: f32 = 34.0;
/// The most width of a value, such as a long font name.
const VALUE_W: f32 = 160.0;

pub(super) struct Offer {
    card: SettingsSuggestion,
    /// The sample shows it, and only then the owner can keep it.
    looks: bool,
    /// The sample shows the theme of now again while the button is down.
    compares: bool,
    /// The agent suggested another one since the look started.
    has_newer: bool,
    /// What it does to the files of now, or why it cannot. `None` until the files are read.
    checked: Option<Result<Suggested, String>>,
    /// What `checked` comes from. `None` while an edit is on its way.
    seen: Option<Seen>,
    /// Since when the card shows this.
    since: Instant,
    /// Since when it shows one of this agent, with the same buttons.
    agent_since: Instant,
}

/// The files and the theme behind a check.
#[derive(Clone)]
struct Seen {
    files: [Arc<ConfigText>; 2],
    now: InUse,
    given: Option<ThemeValues>,
}

impl PartialEq for Seen {
    fn eq(&self, other: &Self) -> bool {
        let files = self.files.iter().zip(&other.files);
        files.into_iter().all(|(a, b)| Arc::ptr_eq(a, b))
            && (&self.now, &self.given) == (&other.now, &other.given)
    }
}

impl Appearance {
    /// True when a look was on. The suggestion itself still waits for an answer.
    pub fn stop_look(&mut self) -> bool {
        self.offer.take_if(|offer| offer.looks).is_some()
    }

    fn looks_at(&self) -> Option<&Offer> {
        self.offer.as_ref().filter(|offer| offer.looks)
    }

    /// What the sample shows.
    pub(super) fn sampled(&self) -> ThemeValues {
        match self.looks_at() {
            Some(Offer {
                checked: Some(Ok(checked)),
                compares: false,
                ..
            }) => checked.values.clone(),
            _ => self.tried(),
        }
    }
}

impl SettingsView {
    /// Shows the suggestion `id` in the sample.
    pub fn look_at(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let offers = open.vault.read(cx).offers();
        let Some(card) = offers.iter().find(|offer| offer.id == id).cloned() else {
            return;
        };
        self.set_scope(ConfigScope::Vault, window, cx);
        self.go_to(Page::Appearance, window, cx);
        self.look.offer = Some(Offer {
            card,
            looks: true,
            compares: false,
            has_newer: false,
            checked: None,
            seen: None,
            since: cx.background_executor().now(),
            agent_since: cx.background_executor().now(),
        });
        self.show(window, cx);
    }

    /// Ends the look for a key. True when one was on.
    pub(super) fn end_look(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ended = self.look.stop_look();
        if ended {
            self.show(window, cx);
        }
        ended
    }

    /// Takes the card that shows now: the one that the owner looks at, else the oldest.
    pub(in super::super) fn sync_offer(&mut self, cx: &App) {
        let last = self.look.offer.take();
        let Some(open) = &self.open else {
            return;
        };
        let list = open.vault.read(cx).offers();
        self.look.offers_rev = open.vault.read(cx).offers_rev();
        if list.is_empty() || self.page != Page::Appearance || !self.query.is_empty() {
            return;
        }
        let looked = last.as_ref().filter(|last| {
            let is_there = list.iter().any(|offer| offer.agent == last.card.agent);
            last.looks && is_there && self.scope == ConfigScope::Vault
        });
        let is_on_its_way = |offer: &SettingsSuggestion| {
            let kept =
                |e: &Edit| matches!(&e.kind, EditKind::Theme { offer: Some(o), .. } if o == offer);
            self.edits.iter().any(kept)
        };
        let card = match looked {
            Some(looked) => Some(&looked.card),
            None => list.iter().find(|offer| !is_on_its_way(offer)),
        };
        let Some(card) = card.cloned() else {
            return;
        };
        let looks = looked.is_some();
        let now = self.theme_of(ConfigScope::Vault, None);
        let files = self.files.as_ref().filter(|_| self.edits.is_empty());
        let seen = files.map(|files| Seen {
            files: [files.vault.clone(), files.global.clone()],
            now: now.clone(),
            given: self.look.given.clone(),
        });
        let checked = match &last {
            Some(last) if last.card == card && seen.is_some() && last.seen == seen => {
                last.checked.clone()
            }
            _ => self.check_offer(&card, &now),
        };
        let has_newer = !list.contains(&card);
        let same = last
            .as_ref()
            .filter(|last| (&last.card, last.looks, &last.checked) == (&card, looks, &checked));
        let is_first = looks && last.as_ref().is_some_and(|last| last.checked.is_none());
        let started = cx.background_executor().now();
        let buttons = |looks, checked: &Option<Result<_, _>>| {
            (looks, checked.as_ref().is_some_and(Result::is_ok))
        };
        let same_agent = last.as_ref().filter(|last| {
            last.card.agent == card.agent
                && buttons(last.looks, &last.checked) == buttons(looks, &checked)
        });
        let offer = Offer {
            looks,
            has_newer,
            compares: same.is_some_and(|last| last.compares),
            since: same.map_or(started, |last| last.since),
            agent_since: same_agent.map_or(started, |last| last.agent_since),
            seen,
            card,
            checked,
        };
        if is_first && let Some(Ok(checked)) = &offer.checked {
            if let Some(dark) = mode_of(&checked.steps) {
                self.look.dark = dark;
            }
            self.look.wrong.clear();
        }
        self.look.offer = Some(offer);
    }

    /// Checks the values again, as the files can differ from those that the engine saw.
    fn check_offer(
        &self,
        card: &SettingsSuggestion,
        now: &InUse,
    ) -> Option<Result<Suggested, String>> {
        let text = match &self.file(ConfigScope::Vault)?.text {
            Ok(text) => text.as_deref().unwrap_or(STARTER),
            Err(why) => return Some(Err(why.clone())),
        };
        let given = self.look.given.as_ref();
        let checked = suggest(&card.changes, text, now, given, |scope, path| {
            self.current(scope, path)
        });
        Some(checked.map_err(|why| why.join(" ")))
    }

    fn compare(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(offer) = &mut self.look.offer
            && offer.compares != on
        {
            offer.compares = on;
            self.draw_sample(cx);
            cx.notify();
        }
    }

    fn discard_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self
            .look
            .offer
            .take_if(|offer| settled(offer.agent_since, cx))
        else {
            return;
        };
        self.answer_offer(&offer.card, SettingsOutcome::Discarded, cx);
        self.show(window, cx);
    }

    /// Writes what the sample shows, when no other edit waits.
    pub(in super::super) fn keep_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.look.offer.as_ref().is_some_and(|offer| offer.compares) {
            return self.compare(false, cx);
        }
        let Some(Offer {
            card,
            checked: Some(Ok(checked)),
            since,
            ..
        }) = self.look.looks_at()
        else {
            return;
        };
        if !settled(*since, cx) || !self.edits.is_empty() {
            return;
        }
        let edit = Edit {
            scope: ConfigScope::Vault,
            changes: checked.changes.clone(),
            kind: EditKind::Theme {
                said: SAVED.into(),
                undo: None,
                offer: Some(card.clone()),
            },
            script: self.script(cx),
        };
        self.push_edit(edit, window, cx);
    }

    pub(in super::super) fn answer_offer(
        &self,
        card: &SettingsSuggestion,
        outcome: SettingsOutcome,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &self.open {
            (open.vault).update(cx, |v, cx| v.answer_offer(card, outcome, cx));
        }
    }

    pub(in super::super) fn offer_card(
        &self,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let offer = self.look.offer.as_ref()?;
        let small = |text: String, color: Color| {
            div()
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(17.)))
                .text_color(fill(color))
                .child(text)
        };
        let says = match &offer.checked {
            Some(Err(why)) => small(why.clone(), p.error),
            Some(Ok(checked)) => {
                let text = format!("{}. Not saved yet.", summary(&checked.steps));
                small(text, p.muted)
            }
            None => small("Not saved yet.".into(), p.muted),
        }
        .w_full();
        let newer = offer.has_newer.then(|| {
            let agent = sidebar::agent_name(&offer.card.agent);
            small(
                format!("{agent} has a newer one. It shows after your answer."),
                p.muted,
            )
            .pl(px(17.))
            .debug_selector(|| "offer-newer".into())
        });
        let good = match &offer.checked {
            Some(Ok(checked)) => Some(checked),
            _ => None,
        };
        let id = offer.card.id;
        let button = |name: &'static str, text: &'static str| {
            let button = div()
                .id(name)
                .debug_selector(move || name.into())
                .tab_stop(true)
                .focusable()
                .flex_none();
            boxed(button, &SharedString::new_static(text), p).h(px(28.))
        };
        let look = (good.is_some() && !offer.looks).then(|| {
            press(button("offer-look", "Look"), cx, move |this, window, cx| {
                if (this.look.offer.as_ref()).is_some_and(|offer| settled(offer.since, cx)) {
                    this.look_at(id, window, cx);
                }
            })
        });
        let compare = (good.is_some() && offer.looks).then(|| self.compare_button(&button, cx));
        let discard = press(button("offer-discard", "Discard"), cx, Self::discard_offer);
        let keep = (good.is_some() && offer.looks).then(|| {
            let keep = button("offer-keep", "Keep")
                .bg(fill(p.text))
                .border_color(fill(p.text))
                .text_color(fill(p.page))
                .font_weight(MEDIUM)
                .when(!self.edits.is_empty(), |d| d.opacity(0.5));
            press(keep, cx, Self::keep_offer)
        });
        let head = h_flex()
            .w_full()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(fill(p.agent)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .debug_selector(|| "offer-title".into())
                            .child(offer_title(&offer.card)),
                    )
                    .child(says),
            )
            .children(look)
            .children(compare)
            .child(discard)
            .children(keep);
        let list = good.filter(|_| offer.looks).map(|checked| {
            v_flex()
                .id("offer-steps")
                .debug_selector(|| "offer-steps".into())
                .w_full()
                .max_h(px(LIST_H))
                .overflow_y_scroll()
                .pl(px(17.))
                .gap(px(3.))
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(18.)))
                .children(self.step_rows(checked, p))
        });
        // Out of the list, so no scroll hides it.
        let hard = good.filter(|_| offer.looks).and_then(|checked| {
            let text = hard_to_read(&checked.low_contrast)?;
            Some(small(text, p.error).pl(px(17.)))
        });
        let modes = good.filter(|_| offer.looks).and_then(|checked| {
            let text = other_mode(&checked.steps, self.look.dark)?;
            let line = small(text.into(), p.muted).pl(px(17.));
            Some(line.debug_selector(|| "offer-modes".into()))
        });
        Some(
            v_flex()
                .id("offer")
                .debug_selector(|| "offer".into())
                .flex_none()
                .w_full()
                .px(px(20.))
                .py(px(9.))
                .gap(px(5.))
                .border_b_1()
                .border_color(fill(p.line))
                .bg(fill(p.popup))
                .child(head)
                .children(newer)
                .children(list)
                .children(modes)
                .children(hard),
        )
    }

    fn compare_button(
        &self,
        button: &impl Fn(&'static str, &'static str) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let up = |this: &mut Self,
                  _: &gpui_kit::MouseUpEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
            this.compare(false, cx);
        };
        button("offer-compare", "Hold to compare")
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.compare(true, cx)),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(up))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let holds = matches!(ev.keystroke.key.as_str(), "space" | "enter");
                this.compare(holds, cx);
            }))
            .on_key_up(cx.listener(|this, _, _, cx| this.compare(false, cx)))
    }

    /// Each change from old to new: the colors of each mode, then the rest.
    fn step_rows(&self, checked: &Suggested, p: Skin) -> Vec<Div> {
        let group = |step: &Step| match step.part {
            Part::Color { dark: false, .. } => "Light",
            Part::Color { dark: true, .. } => "Dark",
            _ => "",
        };
        let row = |name: &'static str| {
            let steps = checked.steps.iter().filter(|step| group(step) == name);
            let steps: Vec<Div> = steps
                .map(|step| self.step_words(step, &checked.values, p))
                .collect();
            if steps.is_empty() {
                return None;
            }
            let steps = h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x(px(14.))
                .children(steps);
            let label = div().flex_none().w(px(GROUP_W)).text_color(fill(p.muted));
            Some(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(8.))
                    .when(!name.is_empty(), |d| d.child(label.child(name)))
                    .child(steps),
            )
        };
        ["Light", "Dark", ""].into_iter().filter_map(row).collect()
    }

    fn step_words(&self, step: &Step, after: &ThemeValues, p: Skin) -> Div {
        let muted = || div().text_color(fill(p.muted));
        let value = |value: &Value| -> AnyElement {
            let text = match value {
                Value::String(text) => sidebar::plain(text),
                other => other.to_string(),
            };
            match step.part {
                Part::Color { .. } => div()
                    .flex_none()
                    .size(px(DOT))
                    .rounded_full()
                    .border_1()
                    .border_color(tint(p.text, 0.25))
                    .when_some(Color::parse(text.trim_start_matches('#')), |d, color| {
                        d.bg(fill(color))
                    })
                    .into_any_element(),
                _ => div()
                    .max_w(px(VALUE_W))
                    .truncate()
                    .child(text)
                    .into_any_element(),
            }
        };
        let is_missing = self.look.fonts.is_some() && self.lacks_font(step.part, after);
        h_flex()
            .flex_none()
            .gap(px(5.))
            .child(step.part.setting().label)
            .child(muted().child(value(&step.from)))
            .child(muted().child("to"))
            .child(value(&step.to))
            .when(is_missing, |d| {
                d.child(
                    div()
                        .text_color(fill(p.error))
                        .child("(not on this device)"),
                )
            })
    }
}

/// The mode whose colors the sample must show, when it is only one.
fn mode_of(steps: &[Step]) -> Option<bool> {
    let mode = steps.iter().find(|step| step.part == Part::Mode);
    match mode.and_then(|step| step.to.as_str()) {
        Some("light") => return Some(false),
        Some("dark") => return Some(true),
        _ => {}
    }
    let mut modes = steps.iter().filter_map(|step| match step.part {
        Part::Color { dark, .. } => Some(dark),
        _ => None,
    });
    let first = modes.next()?;
    modes.all(|dark| dark == first).then_some(first)
}

/// Says that the mode which the sample does not show also changes.
fn other_mode(steps: &[Step], dark: bool) -> Option<&'static str> {
    let is_other = |step: &Step| matches!(step.part, Part::Color { dark: d, .. } if d != dark);
    steps.iter().any(is_other).then_some(match dark {
        true => "The light colors change too. Switch the sample to Light to see them.",
        false => "The dark colors change too. Switch the sample to Dark to see them.",
    })
}

/// Such as "4 colors and the text font".
fn summary(steps: &[Step]) -> String {
    let mut colors = [0, 0];
    let (mut first, mut fonts, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
    for step in steps {
        let label = step.part.setting().label;
        match step.part {
            Part::Color { dark, .. } => colors[usize::from(dark)] += 1,
            Part::Font(_) => fonts.push(label),
            Part::Size(_) => sizes.push(label),
            Part::Mode | Part::Base | Part::ListLines => first.push(label),
        }
    }
    let the = |label: &str| format!("the {}", label.to_lowercase());
    let count = |list: &[&str], what: &str| match list {
        [] => None,
        [one] => Some(the(one)),
        many => Some(format!("{} {what}", many.len())),
    };
    let colors = match colors {
        [0, 0] => None,
        [0, 1] | [1, 0] => Some("1 color".to_string()),
        [0, n] | [n, 0] => Some(format!("{n} colors")),
        [light, dark] => Some(format!("{light} light and {dark} dark colors")),
    };
    let mut parts: Vec<String> = first.into_iter().map(the).collect();
    parts.extend(colors);
    parts.extend(count(&fonts, "fonts"));
    parts.extend(count(&sizes, "sizes"));
    let text = and(&parts);
    let mut letters = text.chars();
    match letters.next() {
        Some(letter) => letter.to_uppercase().chain(letters).collect(),
        None => text,
    }
}

fn and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn hard_to_read(low: &[LowContrast]) -> Option<String> {
    let name = |low: &LowContrast| {
        let label = low.part.setting().label;
        match low.part {
            Part::Color { dark: true, .. } => format!("{label} (dark)"),
            _ => format!("{label} (light)"),
        }
    };
    let names: Vec<String> = low.iter().map(name).collect();
    (!names.is_empty()).then(|| format!("Hard to read: {}.", and(&names)))
}

#[cfg(test)]
impl Appearance {
    /// The name of the card and whether the sample shows it.
    pub fn offered(&self) -> Option<(String, bool)> {
        let offer = self.offer.as_ref()?;
        Some((offer.card.name.clone(), offer.looks))
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }
}

#[cfg(test)]
mod tests {
    use rnote_client::script::theme::{ColorName, FontName, SizeName};

    use super::*;

    fn steps(parts: &[Part]) -> Vec<Step> {
        let step = |part: &Part| Step {
            part: *part,
            from: Value::Null,
            to: Value::Null,
        };
        parts.iter().map(step).collect()
    }

    #[test]
    fn the_card_counts_what_changes() {
        let color = |dark, name| Part::Color { dark, name };
        let page = color(false, ColorName::Page);
        for (parts, want) in [
            (vec![page], "1 color"),
            (
                vec![page, color(true, ColorName::Page)],
                "1 light and 1 dark colors",
            ),
            (
                vec![
                    page,
                    color(false, ColorName::Text),
                    Part::Font(FontName::Text),
                ],
                "2 colors and the text font",
            ),
            (
                vec![
                    Part::Mode,
                    Part::Base,
                    Part::Size(SizeName::Text),
                    Part::Size(SizeName::Radius),
                ],
                "The mode, the theme and 2 sizes",
            ),
        ] {
            assert_eq!(summary(&steps(&parts)), want);
        }
    }

    #[test]
    fn a_look_shows_the_mode_that_changes() {
        let color = |dark| Part::Color {
            dark,
            name: ColorName::Page,
        };
        assert_eq!(mode_of(&steps(&[color(true)])), Some(true));
        assert_eq!(mode_of(&steps(&[color(false)])), Some(false));
        assert_eq!(mode_of(&steps(&[color(false), color(true)])), None);
        assert_eq!(mode_of(&steps(&[Part::Base])), None);
        let mut both = steps(&[Part::Mode, color(false)]);
        both[0].to = "dark".into();
        assert_eq!(mode_of(&both), Some(true));
    }
}
