//! The skins on the Appearance page: a card for each, and the options of the one in use.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, FocusHandle, FontWeight, RenderImage, SharedString, Window, div, px,
    relative,
};
use rnote_client::script::ConfigScope;
use rnote_client::script::config_edit::{BUILT_IN, Choice, Current, Made, SKIN};
use rnote_client::script::skins::{self, PLAIN, Picture, Skin as Found};
use rnote_client::script::theme::{ColorName, Part, ThemeValues};
use serde_json::{Map, Value, json};

use super::super::SettingsView;
use super::super::draw::{Cards, press};
use super::super::rows::{Item, Link};
use super::change::SAVED;
use crate::drawn;
use crate::theme::{self, Skin, fill, tint};
use crate::workspace::ensure_config;

const CARD_W: f32 = 151.0;
/// The most cards that can miss in the last row.
const MOST_GAPS: usize = 4;
/// Width by height, as the pictures that come with rnote have it.
const SHAPE: f32 = 1.6;
const NO_SKIN: &str = "No skin";

const NO_PICTURE: &str = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round">"#,
    r#"<path d="M9.5 3.2 12.8 6.5 7 12.3l-3.3-3.3z"/><path d="M3.7 9 2.6 13.4 7 12.3"/></svg>"#
);

struct Card {
    title: SharedString,
    made: Option<Made>,
    from: String,
    /// The scope whose folder has it. `None` for one that comes with rnote.
    home: Option<ConfigScope>,
    picture: Option<Picture>,
}

impl Card {
    /// The value of the config names its skin.
    fn is(&self, skin: &Value) -> bool {
        let made = self.made.as_ref();
        made.is_some_and(|made| skin["name"] == *made.name) && skin["from"] == *self.from
    }
}

/// A choice of the skin in use.
pub struct OptionRow {
    name: String,
    choice: Choice,
    now: Value,
    skin: SharedString,
    /// The place of its first control in [`Skins::handles`].
    start: usize,
    pub first: bool,
    pub last: bool,
}

impl OptionRow {
    fn len(&self) -> usize {
        match &self.choice {
            Choice::Texts(texts) => texts.len(),
            Choice::Switch(_) => 1,
        }
    }

    fn at(&self) -> usize {
        let Choice::Texts(texts) = &self.choice else {
            return 0;
        };
        let now = self.now.as_str();
        texts
            .iter()
            .position(|t| Some(t.as_str()) == now)
            .unwrap_or(0)
    }
}

/// What the files say about the skin of the scope that shows.
#[derive(Default)]
struct InUse {
    cards: Vec<Card>,
    on: Option<usize>,
    /// The skin of the scope, and what a vault has with none of its own.
    now: Option<Value>,
    below: Option<Value>,
    link: Option<Link>,
    /// The file with the call of the skin, and its line.
    place: Option<(ConfigScope, Option<usize>)>,
}

#[derive(Default)]
pub struct Skins {
    all: InUse,
    /// The scope whose scripts give a skin that its config does not say.
    hidden: Option<ConfigScope>,
    /// Of the cards, then of the controls of each option.
    handles: Vec<FocusHandle>,
    /// `None` while a picture loads, and for a file that is none.
    pictures: HashMap<Picture, Option<Arc<RenderImage>>>,
}

fn is_plain(skin: &Value) -> bool {
    skin["from"] == BUILT_IN && skin["name"] == PLAIN
}

fn value(name: &str, from: &str, options: Map<String, Value>) -> Value {
    json!({ "name": name, "from": from, "options": options })
}

fn default(choice: &Choice) -> Value {
    match choice {
        Choice::Texts(texts) => texts[0].clone().into(),
        Choice::Switch(on) => (*on).into(),
    }
}

/// `nightSky` and `night-sky` as "Night sky".
fn for_a_person(name: &str) -> SharedString {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            _ if out.is_empty() => out.extend(c.to_uppercase()),
            '-' | '_' => out.push(' '),
            _ if c.is_uppercase() && out.ends_with(char::is_lowercase) => {
                out.push(' ');
                out.extend(c.to_lowercase());
            }
            _ => out.push(c),
        }
    }
    out.into()
}

impl Skins {
    /// The cards and the controls that belong together, as places in `handles`.
    fn groups(&self, items: &[Item]) -> Vec<std::ops::Range<usize>> {
        let options = items.iter().filter_map(|item| match item {
            Item::SkinOption(row) => Some(row.start..row.start + row.len()),
            _ => None,
        });
        std::iter::once(0..self.all.cards.len())
            .chain(options)
            .collect()
    }

    pub fn handle(&self, item: &Item) -> Option<FocusHandle> {
        let at = match item {
            Item::Skins if self.all.link.is_none() => self.all.on?,
            Item::SkinOption(row) => row.start + row.at(),
            _ => return None,
        };
        self.handles.get(at).cloned()
    }

    pub fn holds_focus(&self, item: &Item, window: &Window) -> bool {
        let place = match item {
            Item::Skins => 0..self.all.cards.len(),
            Item::SkinOption(row) => row.start..row.start + row.len(),
            _ => return false,
        };
        let handles = self.handles.get(place).unwrap_or_default();
        handles.iter().any(|handle| handle.is_focused(window))
    }

    /// The control beside the one with the keyboard.
    pub fn beside(&self, items: &[Item], left: bool, window: &Window) -> Option<FocusHandle> {
        let at = self.handles.iter().position(|h| h.is_focused(window))?;
        let group = self.groups(items).into_iter().find(|g| g.contains(&at))?;
        let to = match left {
            true => at.saturating_sub(1).max(group.start),
            false => (at + 1).min(group.end - 1),
        };
        self.handles.get(to).cloned()
    }

    pub fn drop_pictures(&mut self, cx: &mut App) {
        for image in self.pictures.drain().filter_map(|(_, image)| image) {
            cx.drop_image(image, None);
        }
    }

    /// The skin in use, when the scope that shows can change its options.
    fn made(&self) -> Option<&Made> {
        let all = &self.all;
        all.cards[all.on.filter(|_| all.link.is_none())?]
            .made
            .as_ref()
    }

    /// The link of a value that the skin in use sets.
    pub fn source(&self) -> Option<Link> {
        let (scope, line) = self.all.place?;
        Some(("Set by the skin".into(), scope, line))
    }

    /// The words of the page that a search finds.
    pub fn words(&self) -> String {
        let titles = self.all.cards.iter().map(|card| card.title.as_ref());
        let options = self.made().into_iter().flat_map(|made| &made.options);
        let options = options.map(|(name, _)| name.as_str());
        titles.chain(options).collect::<Vec<_>>().join(" ")
    }

    /// What the config of `scope` gets for a card. `None` takes its skin out.
    fn pick(&self, at: usize, scope: ConfigScope) -> Option<Value> {
        let below = self.all.below.as_ref().filter(|below| !is_plain(below));
        let card = &self.all.cards[at];
        let Some(made) = &card.made else {
            return below.map(|_| value(PLAIN, BUILT_IN, Map::new()));
        };
        let is_below = below.is_some_and(|below| card.is(below));
        let is_here = card.home.is_none_or(|home| home == scope);
        let is_inherited = is_below && card.home != Some(scope);
        (is_here && !is_inherited).then(|| value(&made.name, &card.from, Map::new()))
    }
}

impl SettingsView {
    /// The skin in the file of `scope` with its line, or the line of the code that decides.
    fn skin_in(&self, scope: ConfigScope) -> Result<Option<(Value, Option<usize>)>, Option<usize>> {
        match self.current(scope, SKIN) {
            None => Err(None),
            Some(Current::Code { line }) => Err(Some(line)),
            Some(Current::Unset) => Ok(None),
            Some(Current::Plain { value, line }) => Ok(Some((value, (line > 0).then_some(line)))),
        }
    }

    fn skins_in_use(&self) -> InUse {
        let scope = self.scope;
        let in_vault = scope == ConfigScope::Vault;
        let below = match in_vault {
            true => self.skin_in(ConfigScope::Global),
            false => Ok(None),
        };
        let (found, home) = match (self.skin_in(scope), &below) {
            (Ok(None), Ok(Some(_)) | Err(_)) => (below.clone(), ConfigScope::Global),
            (own, _) => (own, scope),
        };
        let below = below.ok().flatten().map(|(below, _)| below);
        let cards = self.skin_cards(below.as_ref());
        let link = |home, line| Some((self.code_text(home, line), home, line));
        let (now, line) = match found {
            Ok(found) => found.unzip(),
            Err(line) => {
                return InUse {
                    cards,
                    below,
                    link: link(home, line),
                    place: Some((home, line)),
                    ..InUse::default()
                };
            }
        };
        let is_it = |card: &Card, now: &Value| {
            let is_there = card.home.is_none_or(|of| of == home);
            is_there && card.is(now)
        };
        let on = match &now {
            Some(now) if !is_plain(now) => cards.iter().position(|card| is_it(card, now)),
            _ => Some(0),
        };
        let hidden = self.look.skins.hidden.filter(|of| in_vault || *of == scope);
        let hidden = hidden.filter(|_| now.is_none());
        let line = line.flatten();
        let link = match on {
            _ if hidden.is_some() => hidden.and_then(|of| link(of, None)),
            None => link(home, line),
            _ => None,
        };
        let place = match hidden {
            Some(of) => Some((of, None)),
            None => now.is_some().then_some((home, line)),
        };
        InUse {
            cards,
            place,
            on: on.filter(|_| hidden.is_none()),
            now,
            below,
            link,
        }
    }

    fn skin_cards(&self, below: Option<&Value>) -> Vec<Card> {
        let mut cards = vec![Card {
            title: NO_SKIN.into(),
            made: None,
            from: BUILT_IN.into(),
            home: None,
            picture: None,
        }];
        let card = |skin: &Found, home| Card {
            title: skin.made.title.clone().into(),
            made: Some(skin.made.clone()),
            from: skin.from.clone(),
            home,
            picture: skin.picture.clone(),
        };
        cards.extend(skins::built_in().iter().map(|skin| card(skin, None)));
        let Some(files) = &self.files else {
            return cards;
        };
        let own = files.skins(self.scope).iter();
        cards.extend(own.map(|skin| card(skin, Some(self.scope))));
        if self.scope == ConfigScope::Vault
            && let Some(below) = below
        {
            // The one that the vault has from the folder of all vaults.
            let all = files.skins(ConfigScope::Global).iter();
            let all = all.map(|skin| card(skin, Some(ConfigScope::Global)));
            cards.extend(all.filter(|card| card.is(below)));
        }
        cards
    }

    /// The scripts gave a value for `part` that they would not give without the skin.
    pub(super) fn is_by_skin(&self, part: Part) -> bool {
        let given = self.facts.theme.as_ref();
        given.is_some_and(|given| {
            given.has_skin() && given.get(part) != given.without_skin().get(part)
        }) && self.look.skins.all.place.is_some()
    }

    pub(super) fn read_skins(&mut self) {
        // While a change is on its way, what was true before it stays.
        if self.knows_vault_facts() {
            let given = self.facts.theme.as_ref();
            let given = given.and_then(ThemeValues::skin_scope);
            self.look.skins.hidden = given.filter(|of| matches!(self.skin_in(*of), Ok(None)));
        }
        self.look.skins.all = self.skins_in_use();
    }

    pub(super) fn add_skins(&self, out: &mut Vec<Item>) {
        out.push(Item::Skins);
        let skins = &self.look.skins;
        let (Some(made), Some(now)) = (skins.made(), &skins.all.now) else {
            return;
        };
        let card = skins.all.on.map(|at| &skins.all.cards[at]);
        // A vault cannot name a file in the folder of all vaults.
        if card.is_some_and(|card| card.home.is_some_and(|home| home != self.scope)) {
            return;
        }
        let mut start = skins.all.cards.len();
        let count = made.options.len();
        for (i, (name, choice)) in made.options.iter().enumerate() {
            let said = now["options"].get(name).cloned();
            let row = OptionRow {
                name: name.clone(),
                choice: choice.clone(),
                now: said.unwrap_or_else(|| default(choice)),
                skin: made.title.clone().into(),
                start,
                first: i == 0,
                last: i + 1 == count,
            };
            start += row.len();
            out.push(Item::SkinOption(row));
        }
    }

    /// Makes the handles of the controls and loads the pictures that show for the first time.
    pub(super) fn show_skins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = &mut self.look.skins;
        let count = look.groups(&self.items).last().map_or(0, |group| group.end);
        while look.handles.len() < count {
            look.handles.push(cx.focus_handle().tab_stop(true));
        }
        if !self.items.iter().any(|item| matches!(item, Item::Skins)) {
            return;
        }
        let paths = look
            .all
            .cards
            .iter()
            .filter_map(|card| card.picture.clone());
        let new: Vec<Picture> = paths
            .filter(|picture| !look.pictures.contains_key(picture))
            .collect();
        if new.is_empty() {
            return;
        }
        // The file of a picture changed, so the old one goes.
        let is_old = |old: &Picture| new.iter().any(|new| new.path == old.path);
        let old = look.pictures.extract_if(|picture, _| is_old(picture));
        for image in old.filter_map(|(_, image)| image) {
            cx.drop_image(image, None);
        }
        let all = new.iter().cloned();
        look.pictures.extend(all.map(|picture| (picture, None)));
        // One after the other, as a load is big and takes a thread.
        cx.spawn_in(window, async move |this, cx| {
            for picture in new {
                let path = picture.path.clone();
                let read = cx.background_spawn(async move { drawn::preview(&path) });
                let image = read.await.ok();
                let is_open = this.update(cx, |this, cx| {
                    if let Some(place) = this.look.skins.pictures.get_mut(&picture) {
                        *place = image;
                        cx.notify();
                    }
                });
                if is_open.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn pick_skin(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A click on a skin says that it has to show.
        if theme::is_skin_off(cx) {
            theme::turn_skin(false, cx);
        }
        let skins = &self.look.skins;
        if skins.all.on == Some(at) && self.next_skin().is_none() {
            return;
        }
        let change = (SKIN.to_string(), skins.pick(at, self.scope));
        self.change_theme(vec![change], SAVED.into(), window, cx);
    }

    /// What a change that still waits gives the scope as its skin.
    fn next_skin(&self) -> Option<Option<&Value>> {
        let edits = self.edits.iter().rev();
        let changes = edits.filter(|edit| edit.scope == self.scope);
        let mut changes = changes.flat_map(|edit| &edit.changes);
        let change = changes.find(|(path, _)| path == SKIN)?;
        Some(change.1.as_ref())
    }

    pub(in super::super) fn set_skin_option(
        &mut self,
        name: &str,
        to: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let all = &self.look.skins.all;
        let (Some(made), Some(now)) = (self.look.skins.made(), &all.now) else {
            return;
        };
        let next = match self.next_skin() {
            Some(next) => next.or(all.below.as_ref()),
            None => Some(now),
        };
        // The page can still show the options of the skin before the next one.
        let is_same = |next: &&Value| ["name", "from"].iter().all(|of| next[of] == now[of]);
        let Some(now) = next.filter(is_same) else {
            return;
        };
        let mut skin = now.clone();
        let is_default = |(of, choice): &(String, Choice)| of == name && default(choice) == to;
        let is_default = made.options.iter().any(is_default);
        if let Some(options) = skin["options"].as_object_mut() {
            match is_default {
                true => options.remove(name),
                false => options.insert(name.into(), to),
            };
        }
        if skin == *now {
            return;
        }
        // The same path of an own skin is another file in each scope.
        let is_below = skin["from"] == BUILT_IN && all.below.as_ref() == Some(&skin);
        let change = (SKIN.to_string(), (!is_below).then_some(skin));
        self.change_theme(vec![change], SAVED.into(), window, cx);
    }

    /// Shows the folder for the own skins of the scope, made first when it is not there.
    pub(super) fn open_skins(&mut self, cx: &mut Context<Self>) {
        let (root, own) = match (self.scope, &self.open) {
            (ConfigScope::Vault, Some(open)) => (Some(open.root.clone()), None),
            _ => (None, self.own_dir.clone()),
        };
        let made = cx.background_spawn(async move { skins_folder(root, own) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |this, cx| match made {
                #[cfg(not(test))]
                Ok(path) => cx.open_with_system(&path),
                #[cfg(test)]
                Ok(path) => cx.set_global(super::super::tests::OpenedFile(path)),
                Err(why) => this.say(format!("rnote cannot open the folder: {why}"), true, cx),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn skin_cards_el(
        &self,
        i: usize,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let skins = &self.look.skins;
        let all = &skins.all;
        let cards = all.cards.iter().zip(&skins.handles).enumerate();
        let cards = cards.map(|(at, (card, handle))| {
            let is_on = all.on == Some(at);
            let is_focused = handle.is_focused(window) && window.last_input_was_keyboard();
            let ring = match (is_on, is_focused) {
                (_, true) => p.text,
                (true, _) => p.accent,
                _ => p.line,
            };
            let has_ring = is_on || is_focused;
            let line = if has_ring { 2. } else { 1. };
            let round = p.sizes.corner(8.);
            let picture = card
                .picture
                .as_ref()
                .and_then(|path| skins.pictures.get(path));
            let picture = match (&card.made, picture) {
                (None, _) => self.page_tile().into_any_element(),
                (_, Some(Some(image))) => {
                    drawn::cover(image.clone(), (round - line).max(0.)).into_any_element()
                }
                _ => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::default()
                            .data(NO_PICTURE.as_bytes())
                            .size(px(26.))
                            .text_color(fill(p.muted)),
                    )
                    .into_any_element(),
            };
            let id = card.title.clone();
            let el = v_flex()
                .id(("skin", at))
                .debug_selector(move || format!("skin-{id}"))
                .flex_1()
                .min_w(px(CARD_W))
                .gap(px(5.))
                .child(
                    div()
                        .w_full()
                        .aspect_ratio(SHAPE)
                        // Both widths take the same room, so a picture does not move.
                        .p(px(if has_ring { 0. } else { 1. }))
                        .child(
                            div()
                                .size_full()
                                .overflow_hidden()
                                .rounded(px(round))
                                .map(|d| match has_ring {
                                    true => d.border_2(),
                                    false => d.border_1(),
                                })
                                .border_color(fill(ring))
                                .bg(fill(p.sidebar))
                                .child(picture),
                        ),
                )
                .child(
                    div()
                        .px(px(1.))
                        .truncate()
                        .text_size(px(p.sizes.ui(12.)))
                        .when(is_on, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(card.title.clone()),
                );
            match all.link {
                Some(_) => el.opacity(0.6),
                None => press(el.track_focus(handle), cx, move |this, window, cx| {
                    this.pick_skin(at, window, cx);
                }),
            }
        });
        let gaps = (0..MOST_GAPS).map(|_| div().flex_1().min_w(px(CARD_W)));
        v_flex()
            .gap(px(10.))
            .child(
                h_flex()
                    .items_start()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(12.))
                    .children(cards)
                    .children(gaps),
            )
            .children(all.link.as_ref().map(|link| {
                let link = self.link_el("skin", link, p, cx);
                h_flex().child(link.track_focus(&self.handles[i]))
            }))
    }

    /// rnote with its own look, in the colors of now.
    fn page_tile(&self) -> Div {
        let given = self.facts.theme.as_ref().filter(|given| given.has_skin());
        let given = given.filter(|_| self.scope == ConfigScope::Vault);
        let values = given.map_or(&self.look.now.values, ThemeValues::without_skin);
        let colors = values.colors(self.look.dark);
        let color = |name: ColorName| colors[name as usize];
        let line = |width: f32, height: f32, color| {
            let line = div().h(px(height)).w(relative(width));
            line.rounded(px(2.)).bg(color)
        };
        let names = [0.7, 0.5, 0.62, 0.44];
        let names = names.map(|w| line(w, 4., tint(color(ColorName::Text), 0.25)));
        let words = [0.9, 0.82, 0.86, 0.5];
        let words = words.map(|w| line(w, 4., tint(color(ColorName::Text), 0.35)));
        h_flex()
            .size_full()
            .items_stretch()
            .bg(fill(color(ColorName::Page)))
            .child(
                v_flex()
                    .w(relative(0.28))
                    .h_full()
                    .px(px(9.))
                    .pt(px(18.))
                    .gap(px(8.))
                    .bg(fill(color(ColorName::Sidebar)))
                    .children(names),
            )
            .child(
                v_flex()
                    .flex_1()
                    .px(px(14.))
                    .pt(px(18.))
                    .gap(px(8.))
                    .child(line(0.5, 7., fill(color(ColorName::Text))))
                    .children(words)
                    .child(line(0.3, 4., fill(color(ColorName::Accent)))),
            )
    }

    pub(super) fn skin_option(
        &self,
        row: &OptionRow,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Div {
        let handle = |at: usize| self.look.skins.handles.get(row.start + at);
        let name = &row.name;
        let control = match &row.choice {
            Choice::Switch(_) => {
                let (id, to) = (name.clone(), name.clone());
                let is_on = row.now == true;
                let el = div()
                    .id("switch")
                    .debug_selector(move || format!("skin-{id}"))
                    .flex_none()
                    .when_some(handle(0), |d, handle| d.track_focus(handle));
                let el = press(el, cx, move |this, window, cx| {
                    this.set_skin_option(&to, (!is_on).into(), window, cx);
                });
                tones.switch(el, is_on, p).into_any_element()
            }
            Choice::Texts(texts) => {
                let texts = texts.iter().enumerate().map(|(at, text)| {
                    let (id, to) = (format!("skin-{name}-{text}"), (name.clone(), text.clone()));
                    let is_on = row.now == **text;
                    let el = tones.segment(for_a_person(text), move || id, is_on, p);
                    let el = el.when_some(handle(at), |d, handle| d.track_focus(handle));
                    press(el, cx, move |this, window, cx| {
                        this.set_skin_option(&to.0, to.1.clone().into(), window, cx);
                    })
                });
                let texts = tones
                    .segments(p)
                    .flex_shrink(1.)
                    .flex_wrap()
                    .children(texts);
                texts.into_any_element()
            }
        };
        let id = name.clone();
        let of = div()
            .min_w_0()
            .truncate()
            .text_size(px(p.sizes.ui(12.)))
            .text_color(fill(p.muted))
            .child(SharedString::from(format!("of {}", row.skin)));
        self.card(
            move || format!("skin-option-{id}"),
            row.first,
            row.last,
            p,
            tones,
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(7.))
                .child(div().flex_none().child(for_a_person(name)))
                .child(of),
        )
        .child(control)
    }
}

fn skins_folder(root: Option<PathBuf>, own: Option<PathBuf>) -> Result<PathBuf, String> {
    let dir = match (&root, own) {
        (Some(root), _) => {
            let config = ensure_config(root).map_err(|e| e.to_string())?;
            config.with_file_name("skins")
        }
        (None, Some(own)) => own.join("skins"),
        (None, None) => return Err("there is no config folder".into()),
    };
    let is_link = fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_symlink());
    if is_link {
        return Err(format!("{} is a link", dir.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

#[cfg(test)]
impl Skins {
    /// The names of the cards, with a `*` for the one that is on.
    pub fn names(&self) -> Vec<String> {
        let cards = self.all.cards.iter().enumerate();
        let name = |(at, card): (usize, &Card)| match self.all.on == Some(at) {
            true => format!("{}*", card.title),
            false => card.title.to_string(),
        };
        cards.map(name).collect()
    }

    pub fn link(&self) -> Option<&str> {
        self.all.link.as_ref().map(|link| link.0.as_ref())
    }

    /// The width of each loaded picture with the name `name`.
    pub fn width_of(&self, name: &str) -> Vec<u32> {
        let all = self.pictures.iter();
        let all = all.filter(|(picture, _)| picture.path.ends_with(name));
        all.filter_map(|(_, image)| Some(image.as_ref()?.size(0).width.0 as u32))
            .collect()
    }

    pub fn has_loaded(&self) -> bool {
        self.pictures.values().all(Option::is_some)
    }

    pub fn has_pictures(&self) -> bool {
        !self.pictures.is_empty() && self.has_loaded()
    }
}
