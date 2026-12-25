//! The menu bar, made from the list of commands.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::on_actions;

use gpui_kit::{App, Global, Menu, MenuItem, NoAction};

use crate::actions::{NewFromTemplate, OpenRecent};
use crate::commands::{Bar, COMMANDS, List, Place, Row, Toggle};

/// What the menu bar shows of the window in front and of the app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// The folders of the vaults, the newest first.
    pub recent: Vec<String>,
    /// The template files, as vault paths.
    pub templates: Vec<String>,
    pub on: Vec<Toggle>,
}

struct Current {
    shown: Shown,
    #[cfg(test)]
    built: usize,
}

impl Global for Current {}

/// Shows `shown`. The menu bar is made again only when that changes a word of it.
pub fn show(shown: Shown, cx: &mut App) {
    if cx
        .try_global::<Current>()
        .is_none_or(|now| now.shown != shown)
    {
        build(shown, cx);
    }
}

/// The keys changed: the menu bar shows them from the keymap.
pub fn keys_changed(cx: &mut App) {
    if let Some(now) = cx.try_global::<Current>() {
        build(now.shown.clone(), cx);
    }
}

fn build(shown: Shown, cx: &mut App) {
    cx.set_menus(Bar::ALL.map(|bar| Menu::new(bar.title()).items(items(bar, &shown))));
    #[cfg(target_os = "macos")]
    mac::adopt();
    #[cfg(test)]
    let built = built(cx) + 1;
    cx.set_global(Current {
        shown,
        #[cfg(test)]
        built,
    });
}

/// How often the menu bar was made.
#[cfg(test)]
pub fn built(cx: &App) -> usize {
    cx.try_global::<Current>().map_or(0, |now| now.built)
}

fn items(bar: Bar, shown: &Shown) -> Vec<MenuItem> {
    let rows = COMMANDS.iter().filter_map(|row| {
        let place = row.menu.filter(|place| place.bar == bar)?;
        Some((row, place))
    });
    let mut rows: Vec<(&Row, Place)> = rows.collect();
    rows.sort_by_key(|(_, place)| place.group);
    let mut out: Vec<MenuItem> = Vec::new();
    let mut group = 0;
    for (row, place) in rows {
        if place.group != group {
            group = place.group;
            out.push(MenuItem::separator());
        }
        let item = item(row, &place, shown);
        match (place.sub, out.last_mut()) {
            (Some(sub), Some(MenuItem::Submenu(menu))) if menu.name == sub => menu.items.push(item),
            (Some(sub), _) => out.push(MenuItem::submenu(Menu::new(sub).items([item]))),
            (None, _) => out.push(item),
        }
    }
    out
}

fn item(row: &Row, place: &Place, shown: &Shown) -> MenuItem {
    let title = match place.on {
        Some((toggle, title)) if shown.on.contains(&toggle) => title,
        _ => place.title,
    };
    if let Some(list) = place.list {
        return MenuItem::submenu(Menu::new(title).items(list_items(list, shown)));
    }
    MenuItem::Action {
        name: title.into(),
        action: (row.action)(),
        os_action: place.os,
        checked: false,
        disabled: false,
    }
}

fn list_items(list: List, shown: &Shown) -> Vec<MenuItem> {
    let (items, none): (Vec<MenuItem>, _) = match list {
        List::Recent => {
            let item = |(i, path): (usize, &String)| {
                MenuItem::action(file_name(path).to_string(), OpenRecent(i))
            };
            let items = shown.recent.iter().enumerate().map(item);
            (items.collect(), "No Recent Vaults")
        }
        List::Templates => {
            let item = |path: &String| {
                let name = rnote_core::strip_md(file_name(path));
                MenuItem::action(name.to_string(), NewFromTemplate(path.clone()))
            };
            (shown.templates.iter().map(item).collect(), "No Templates")
        }
        // macOS fills it.
        #[cfg(target_os = "macos")]
        List::Services => return Vec::new(),
    };
    if items.is_empty() {
        // Nothing handles `NoAction`, so the item is gray.
        return vec![MenuItem::action(none, NoAction)];
    }
    items
}

fn file_name(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests;
