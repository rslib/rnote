//! The Appearance page: the theme of the scope with a live sample.

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, SharedString, Subscription, Window,
    px,
};
use rnote_client::script::ConfigScope;
use rnote_client::script::config_edit::Current;
use rnote_client::script::settings::Page;
use rnote_client::script::theme::{
    BASES, ColorName, FontName, Kind, Mode, Part, SizeName, TABLE, ThemeValues,
};
use serde_json::Value;

use super::SettingsView;
use super::rows::Item;
use crate::fonts::{self, FontNames};
use crate::theme::Look;
use drag::Pick;
use font_list::FontList;
use picker::Picker;
use sample::Sample;
use slider::Slider;

pub(super) use change::Undo;
pub(super) use draw::PAGE_W;

mod change;
mod drag;
mod draw;
mod font_list;
mod picker;
pub(super) mod rows;
mod sample;
mod slider;

/// Who gives a value in the scope that shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    /// The default, or the file for all vaults under a vault.
    Below,
    Own,
    Code(ConfigScope, Option<usize>),
}

struct ColorField {
    name: ColorName,
    input: Entity<InputState>,
    swatch: FocusHandle,
    /// The color in use, which the field shows until someone types.
    shown: String,
    _events: Subscription,
}

struct Controls {
    sample: Entity<Sample>,
    bases: [FocusHandle; BASES.len()],
    colors: Vec<ColorField>,
    sliders: Vec<(SizeName, Entity<Slider>)>,
    _events: Vec<Subscription>,
}

enum Popup {
    Color(ColorName, Entity<Picker>),
    Font(FontName, Entity<FontList>),
}

impl Popup {
    fn is_for(&self, part: Part) -> bool {
        match (self, part) {
            (Popup::Color(name, ..), Part::Color { name: other, .. }) => *name == other,
            (Popup::Font(name, ..), Part::Font(other)) => *name == other,
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct Appearance {
    /// Made when the page shows first.
    controls: Option<Controls>,
    values: ThemeValues,
    sources: Vec<(Part, Source)>,
    /// The colors that the page shows and changes are those of the dark mode.
    dark: bool,
    pub all_colors: bool,
    /// The code of the theme, while it shows.
    pub code: Option<SharedString>,
    /// The row that a click on the sample went to.
    marked: Option<ColorName>,
    /// The fields with a text that is no color.
    wrong: Vec<ColorName>,
    popup: Option<(Popup, Subscription)>,
    /// The value that a move shows in the sample until the end of the move.
    trying: Option<(Part, Value)>,
    undo: Vec<Undo>,
    pub(super) fonts: Option<Arc<FontNames>>,
    /// What the scripts gave last, for the values that code sets.
    given: Option<ThemeValues>,
}

impl Appearance {
    pub fn new(cx: &App) -> Self {
        Self {
            dark: cx.try_global::<Look>().is_some_and(Look::is_dark),
            fonts: fonts::known(cx),
            ..Self::default()
        }
    }

    pub fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    fn source(&self, part: Part) -> Source {
        let found = self.sources.iter().find(|(p, _)| *p == part);
        found.map_or(Source::Below, |(_, source)| *source)
    }

    fn tried(&self) -> ThemeValues {
        let mut values = self.values.clone();
        if let Some((part, value)) = &self.trying {
            values.put(*part, Some(value)).ok();
        }
        values
    }

    /// The look that the sample has with `values`.
    fn look(&self, values: &ThemeValues) -> Look {
        let mut values = values.clone();
        values.mode = if self.dark { Mode::Dark } else { Mode::Light };
        if let Some(fonts) = &self.fonts {
            values.drop_missing_fonts(|name| fonts.has(name));
        }
        Look::new(&values, self.dark)
    }

    fn color_field(&self, name: ColorName) -> Option<&ColorField> {
        let colors = &self.controls.as_ref()?.colors;
        colors.iter().find(|field| field.name == name)
    }

    fn slider(&self, name: SizeName) -> Option<&Entity<Slider>> {
        let sliders = &self.controls.as_ref()?.sliders;
        sliders.iter().find(|(n, _)| *n == name).map(|(_, s)| s)
    }

    pub fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        let controls = self.controls.iter();
        controls.flat_map(|c| c.colors.iter().map(|field| &field.input))
    }

    /// The keyboard is in the search field of the font list.
    pub fn searches_fonts(&self, window: &Window, cx: &App) -> bool {
        match &self.popup {
            Some((Popup::Font(_, list), _)) => list.focus_handle(cx).is_focused(window),
            _ => false,
        }
    }

    /// The row of `part` has the keyboard in one of its controls.
    pub fn holds_focus(&self, item: &Item, window: &Window, cx: &App) -> bool {
        let Some(controls) = &self.controls else {
            return false;
        };
        match item {
            Item::Themes(_) => controls.bases.iter().any(|h| h.is_focused(window)),
            Item::Part(row) => match row.part {
                Part::Color { name, .. } => self.color_field(name).is_some_and(|field| {
                    field.swatch.is_focused(window)
                        || field.input.focus_handle(cx).is_focused(window)
                }),
                _ => false,
            },
            _ => false,
        }
    }

    /// The control that takes the keyboard in the row, when it is one of its own.
    pub fn handle(&self, item: &Item, cx: &App) -> Option<FocusHandle> {
        match item {
            Item::Themes(None) => {
                let at = BASES.iter().position(|b| b == self.values.base())?;
                Some(self.controls.as_ref()?.bases[at].clone())
            }
            Item::Part(row) if row.link.is_none() => match row.part {
                Part::Color { name, .. } => Some(self.color_field(name)?.input.focus_handle(cx)),
                Part::Size(name) => Some(self.slider(name)?.focus_handle(cx)),
                _ => None,
            },
            _ => None,
        }
    }
}

impl SettingsView {
    /// The page is there, or a search that can find its rows.
    fn needs_theme(&self) -> bool {
        self.page == Page::Appearance || !self.query.is_empty()
    }

    /// Reads the theme of the scope that shows from the files and from the edits on their way.
    pub(super) fn read_theme(&mut self) {
        if let Some(given) = &self.facts.theme {
            self.look.given = Some(given.clone());
        }
        if self.needs_theme() {
            (self.look.values, self.look.sources) = self.theme(None);
            if self.look.code.is_some() {
                self.look.code = Some(self.shown_code());
            }
        }
    }

    /// The values that show. `without` leaves out what the file of the scope says about it.
    fn theme(&self, without: Option<Part>) -> (ThemeValues, Vec<(Part, Source)>) {
        let mut values = ThemeValues::default();
        let mut sources: Vec<(Part, Source)> = Part::all().map(|p| (p, Source::Below)).collect();
        let scopes = [ConfigScope::Global, ConfigScope::Vault];
        for scope in scopes {
            let is_own = scope == self.scope;
            if !is_own && self.scope == ConfigScope::Global {
                continue;
            }
            let said = |part: Part| self.current(scope, &part.path());
            let drops_colors = scope == ConfigScope::Vault
                && without != Some(Part::Base)
                && match said(Part::Base) {
                    Some(Current::Unset) => false,
                    Some(Current::Plain { value, .. }) => BASES.iter().any(|b| value == b.name),
                    _ => true,
                };
            // A base of a vault drops the colors of the file for all vaults.
            if drops_colors {
                for (part, source) in &mut sources {
                    if matches!(part, Part::Color { .. }) {
                        values.put(*part, None).ok();
                        *source = Source::Below;
                    }
                }
            }
            for (part, source) in &mut sources {
                match said(*part) {
                    _ if is_own && without == Some(*part) => {}
                    Some(Current::Unset) => {}
                    Some(Current::Plain { value, .. }) => {
                        // A wrong value counts as none, and the notice of the load says it.
                        values.put(*part, Some(&value)).ok();
                        *source = if is_own { Source::Own } else { Source::Below };
                    }
                    code => {
                        let line = match code {
                            Some(Current::Code { line }) => Some(line),
                            _ => None,
                        };
                        *source = Source::Code(scope, line);
                    }
                }
            }
        }
        for (part, source) in &mut sources {
            let from_code = matches!(source, Source::Code(..));
            // The vault can have its own value over the one of the file that shows.
            let is_hidden = self.scope == ConfigScope::Global
                && self.current(ConfigScope::Vault, &part.path()) != Some(Current::Unset);
            if from_code && !is_hidden {
                let value = self.look.given.as_ref().and_then(|given| given.get(*part));
                values.put(*part, value.as_ref()).ok();
            }
        }
        if let Some(given) = &self.facts.theme
            && without.is_none()
            && self.knows_facts()
        {
            for (part, source) in &mut sources {
                let value = given.get(*part);
                let is_same = value == values.get(*part) || self.lacks_font(*part, &values);
                if !matches!(source, Source::Code(..)) && !is_same {
                    values.put(*part, value.as_ref()).ok();
                    *source = Source::Code(self.scope, None);
                }
            }
        }
        (values, sources)
    }

    /// The scripts leave out a font that this device does not have.
    fn lacks_font(&self, part: Part, values: &ThemeValues) -> bool {
        let Part::Font(name) = part else {
            return false;
        };
        let fonts = self.look.fonts.as_ref();
        values
            .font(name)
            .is_some_and(|name| fonts.is_none_or(|fonts| !fonts.has(name)))
    }

    /// Makes the controls of the page the first time, and gives each its value of now.
    pub(super) fn show_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.items.iter().any(Item::is_theme) {
            self.look.popup = None;
            return;
        }
        if self.look.controls.is_none() {
            self.look.controls = Some(self.make_controls(window, cx));
            self.list_fonts(window, cx);
        }
        self.drop_lost_popup();
        // A load that ends in the middle of a move leaves the move as it is.
        let values = self.look.tried();
        let look = self.look.look(&values);
        let colors = values.colors(self.look.dark);
        let wrong = self.look.wrong.clone();
        let Some(controls) = &mut self.look.controls else {
            return;
        };
        controls
            .sample
            .update(cx, |sample, cx| sample.show(look, cx));
        for (name, slider) in &controls.sliders {
            let size = values.size(*name);
            slider.update(cx, |slider, cx| slider.show(size, cx));
        }
        for field in &mut controls.colors {
            let color = colors[field.name as usize].hex();
            let text = field.input.read(cx).value();
            let is_typed = text.as_str() != field.shown;
            let is_typing = is_typed && field.input.focus_handle(cx).is_focused(window);
            if text.as_str() != color && !is_typing && !wrong.contains(&field.name) {
                let color = color.clone();
                (field.input).update(cx, |input, cx| input.set_value(color, window, cx));
            }
            field.shown = color;
        }
    }

    /// The row of the open list can go away or turn into code.
    fn drop_lost_popup(&mut self) {
        let is_there = |popup: &Popup| {
            let rows = self.items.iter().filter_map(|item| match item {
                Item::Part(row) if row.link.is_none() => Some(row.part),
                _ => None,
            });
            rows.into_iter().any(|part| popup.is_for(part))
        };
        if (self.look.popup.as_ref()).is_some_and(|(p, _)| !is_there(p)) {
            (self.look.popup, self.look.trying) = (None, None);
        }
    }

    fn make_controls(&self, window: &mut Window, cx: &mut Context<Self>) -> Controls {
        let sample = cx.new(|_| Sample::new(self.look.look(&self.look.values)));
        let mut events =
            vec![
                cx.subscribe_in(&sample, window, |this, _, name: &ColorName, window, cx| {
                    this.go_to_color(*name, window, cx);
                }),
            ];
        let mut colors = Vec::new();
        let mut sliders = Vec::new();
        for setting in &TABLE {
            match setting.kind {
                Kind::Color(name, _) => {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    let events = cx.subscribe_in(&input, window, move |this, _, ev, window, cx| {
                        if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            this.commit_color(name, window, cx);
                        }
                    });
                    colors.push(ColorField {
                        name,
                        input,
                        swatch: cx.focus_handle().tab_stop(true),
                        shown: String::new(),
                        _events: events,
                    });
                }
                Kind::Size { name, .. } => {
                    let slider = cx.new(|cx| Slider::new(name, window, cx));
                    events.push(cx.subscribe_in(
                        &slider,
                        window,
                        move |this, _, pick: &Pick<f32>, window, cx| {
                            let value = rnote_client::script::theme::size_value;
                            this.on_pick(Part::Size(name), pick.map(|v| value(*v)), window, cx);
                        },
                    ));
                    sliders.push((name, slider));
                }
                _ => {}
            }
        }
        Controls {
            sample,
            bases: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            colors,
            sliders,
            _events: events,
        }
    }

    pub(super) fn list_fonts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.look.fonts.is_some() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let names = fonts::list(cx).await;
            this.update_in(cx, |this, window, cx| {
                this.look.fonts = Some(names);
                this.show(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows a value in the sample only, writes it, or shows the one of the config again.
    fn on_pick(
        &mut self,
        part: Part,
        pick: Pick<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look.trying = None;
        match pick {
            Pick::Try(value) => self.look.trying = Some((part, value)),
            Pick::Take(value) => return self.set_part(part, value, window, cx),
            Pick::Leave => {}
        }
        let look = self.look.look(&self.look.tried());
        if let Some(controls) = &self.look.controls {
            controls
                .sample
                .update(cx, |sample, cx| sample.show(look, cx));
        }
    }

    /// Goes to the row of `name` after a click on the sample.
    pub fn go_to_color(&mut self, name: ColorName, window: &mut Window, cx: &mut Context<Self>) {
        self.look.marked = Some(name);
        self.look.all_colors |= !name.is_main();
        if !self.query.is_empty() {
            self.page = Page::Appearance;
            self.clear_search(window, cx);
        }
        self.show(window, cx);
        let is_it = |item: &Item| match item {
            Item::Part(row) => matches!(row.part, Part::Color { name: n, .. } if n == name),
            _ => false,
        };
        if let Some(i) = self.items.iter().position(is_it) {
            self.scroll.scroll_to_item(i);
        }
    }

    /// Shows the colors of the mode that the config sets.
    pub(super) fn follow_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = match self.look.values.mode {
            Mode::System => cx.global::<Look>().dark_window,
            mode => mode == Mode::Dark,
        };
        if dark != self.look.dark {
            self.show_mode(dark, window, cx);
        }
    }

    /// Gives the keyboard to the control of `part`, as its Reset or Fix button goes away.
    pub(super) fn focus_part(&self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        let is_it = |item: &Item| matches!(item, Item::Part(row) if row.part == part);
        let handle = match part {
            Part::Color { name, .. } => self.look.color_field(name).map(|f| f.swatch.clone()),
            Part::Size(name) => self.look.slider(name).map(|s| s.focus_handle(cx)),
            _ => (self.items.iter().position(is_it)).map(|i| self.handles[i].clone()),
        };
        if let Some(handle) = handle {
            window.focus(&handle, cx);
        }
    }

    /// Shows and changes the colors of the other mode.
    pub fn show_mode(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_colors(window, cx);
        self.look.dark = dark;
        self.look.wrong.clear();
        self.show(window, cx);
    }

    /// Scrolls the row of `part` up when a list of `height` does not fit under it, as a list
    /// over the row covers the sample.
    fn make_room(&self, part: Part, height: f32) {
        let is_it = |item: &Item| matches!(item, Item::Part(row) if row.part == part);
        let Some(at) = self.items.iter().position(is_it) else {
            return;
        };
        let Some(row) = self.scroll.bounds_for_item(at) else {
            return;
        };
        let (area, mut offset) = (self.scroll.bounds(), self.scroll.offset());
        let missing = row.bottom() + offset.y + px(height) - area.bottom();
        let room = row.top() + offset.y - area.top();
        offset.y -= missing.min(room).max(px(0.));
        self.scroll.set_offset(offset);
    }

    pub fn open_picker(&mut self, name: ColorName, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_colors(window, cx);
        self.look.wrong.clear();
        let dark = self.look.dark;
        let color = self.look.values.colors(dark)[name as usize];
        let picker = cx.new(|cx| Picker::new(color, cx));
        let events = cx.subscribe_in(&picker, window, move |this, _, pick, window, cx| {
            if let Pick::Try(color) = pick
                && let Some(field) = this.look.color_field(name)
            {
                let color = color.hex();
                (field.input.clone()).update(cx, |input, cx| input.set_value(color, window, cx));
            }
            let pick: Pick<Value> = Pick::map(pick, |color| color.hex().into());
            let is_back = pick == Pick::Leave;
            this.on_pick(Part::Color { dark, name }, pick, window, cx);
            if is_back {
                this.show(window, cx);
            }
        });
        window.focus(&picker.focus_handle(cx), cx);
        self.make_room(Part::Color { dark, name }, picker::HEIGHT);
        self.look.popup = Some((Popup::Color(name, picker), events));
        self.show(window, cx);
    }

    pub fn open_fonts(&mut self, name: FontName, window: &mut Window, cx: &mut Context<Self>) {
        let Some(names) = self.look.fonts.clone() else {
            return;
        };
        self.commit_colors(window, cx);
        let now = self.font_label(name);
        let list = cx.new(|cx| FontList::new(name, &now, names, window, cx));
        let events = cx.subscribe_in(&list, window, move |this, _, pick, window, cx| {
            let pick = Pick::map(pick, |font| this.font_value(name, font));
            let is_done = matches!(pick, Pick::Take(_));
            this.on_pick(Part::Font(name), pick, window, cx);
            if is_done {
                this.close_popup(window, cx);
            }
        });
        window.focus(&list.focus_handle(cx), cx);
        self.make_room(Part::Font(name), font_list::HEIGHT);
        self.look.popup = Some((Popup::Font(name, list), events));
        cx.notify();
    }

    /// Closes the open list. A color that still moves goes back.
    pub(super) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((popup, events)) = self.look.popup.take() else {
            return;
        };
        self.look.trying = None;
        match popup {
            Popup::Color(name, picker) => {
                picker.update(cx, |picker, cx| picker.cancel(cx));
                // The last word of the picker comes after this update.
                cx.defer(move |_| drop(events));
                if let Some(field) = self.look.color_field(name) {
                    window.focus(&field.swatch.clone(), cx);
                }
                self.show(window, cx);
            }
            Popup::Font(name, ..) => {
                let is_row =
                    |item: &Item| matches!(item, Item::Part(row) if row.part == Part::Font(name));
                if let Some(i) = self.items.iter().position(is_row) {
                    window.focus(&self.handles[i].clone(), cx);
                }
                self.on_pick(Part::Font(name), Pick::Leave, window, cx);
            }
        }
        cx.notify();
    }

    /// True when an undo is for the theme and not for a field or an open popup.
    pub(super) fn takes_undo(&self, window: &Window, cx: &App) -> bool {
        self.look.popup.is_none()
            && !self.typing(window, cx)
            && self.items.iter().any(Item::is_theme)
    }

    /// True when the page took the key.
    pub(super) fn theme_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (key, mods) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers);
        let is_command = mods.secondary(cx) || mods.control || mods.alt;
        if key == "z" && mods.secondary(cx) && !mods.shift && !mods.alt {
            let can = self.takes_undo(window, cx);
            if can {
                self.undo(window, cx);
            }
            return can;
        }
        if is_command {
            return false;
        }
        match &self.look.popup {
            Some((Popup::Color(_, picker), _)) => {
                let picker = picker.clone();
                match key {
                    "escape" => self.close_popup(window, cx),
                    "enter" | "space" => {
                        picker.update(cx, |picker, cx| picker.release(cx));
                        self.close_popup(window, cx);
                    }
                    "tab" => picker.update(cx, |picker, cx| picker.next(window, cx)),
                    _ => {
                        picker.update(cx, |picker, cx| picker.on_key(ev, window, cx));
                    }
                }
                cx.notify();
                return true;
            }
            Some((Popup::Font(_, list), _)) => {
                let list = list.clone();
                match key {
                    "escape" => self.close_popup(window, cx),
                    "up" | "down" => list.update(cx, |list, cx| list.step(key == "down", cx)),
                    "enter" => list.update(cx, |list, cx| {
                        if let Some(name) = list.marked() {
                            cx.emit(Pick::Take(name));
                        }
                    }),
                    "tab" => {}
                    _ => return false,
                }
                return true;
            }
            None => {}
        }
        let Some(controls) = &self.look.controls else {
            return false;
        };
        match key {
            "escape" => {
                let mut sliders = controls.sliders.iter().map(|(_, slider)| slider);
                let moving = sliders.find(|slider| slider.read(cx).is_moving());
                let Some(slider) = moving.cloned() else {
                    return false;
                };
                slider.update(cx, |slider, cx| slider.cancel(cx));
            }
            "left" | "right" => {
                let bases = &controls.bases;
                let Some(at) = bases.iter().position(|h| h.is_focused(window)) else {
                    return false;
                };
                let to = match key {
                    "left" => at.saturating_sub(1),
                    _ => (at + 1).min(bases.len() - 1),
                };
                window.focus(&bases[to].clone(), cx);
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}

impl<T> Pick<T> {
    fn map<U>(&self, f: impl FnOnce(&T) -> U) -> Pick<U> {
        match self {
            Pick::Try(value) => Pick::Try(f(value)),
            Pick::Take(value) => Pick::Take(f(value)),
            Pick::Leave => Pick::Leave,
        }
    }
}

#[cfg(test)]
impl Appearance {
    pub fn values(&self) -> &ThemeValues {
        &self.values
    }

    fn controls(&self) -> &Controls {
        self.controls.as_ref().expect("the page showed")
    }

    pub fn sample_look(&self, cx: &App) -> Look {
        self.controls().sample.read(cx).look().clone()
    }

    pub fn sample_draws(&self, cx: &App) -> usize {
        self.controls().sample.read(cx).draws
    }

    pub fn hex_input(&self, name: ColorName) -> Entity<InputState> {
        self.color_field(name).expect("each color").input.clone()
    }

    pub fn slider_focus(&self, name: &str, cx: &App) -> FocusHandle {
        let mut sliders = self.controls().sliders.iter();
        let slider = sliders.find(|(n, _)| Part::Size(*n).setting().name == name);
        slider.expect("each size").1.focus_handle(cx)
    }

    pub fn listed_fonts(&self, cx: &App) -> Vec<SharedString> {
        match &self.popup {
            Some((Popup::Font(_, list), _)) => list.read(cx).names_in_order(),
            _ => Vec::new(),
        }
    }
}
