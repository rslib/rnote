//! The rows of the settings: what each one says and what its control does.

use gpui_kit::{App, SharedString};
use rnote_client::release::Channel;
use rnote_client::script::config_edit::{Call, Current, Found};
use rnote_client::script::settings::{
    ATTACHMENTS, ENCRYPTION, HIDE, Kind, LOCK_AFTER, Page, SETTINGS, Setting, setting,
};
use rnote_client::script::{ConfigScope, EXT_CONFIG_FILE};
use serde_json::{Map, Value};

use super::SettingsView;
use super::appearance::rows::{PartRow, Side};
use super::appearance::skins::OptionRow;
use super::files::ConfigText;
use super::keyboard::KeyRow;
use crate::sidebar::agent_name;
use crate::tools::{State, Tools};
use crate::updates;

const ON_THIS: &str = if cfg!(target_os = "macos") {
    "On this Mac"
} else {
    "On this computer"
};

/// One child of the page, so the scroll can find it.
pub(super) enum Item {
    Title(SharedString),
    /// The scripts of the vault wait for an answer.
    Waits,
    /// A file cannot be read or changed.
    Problem(SharedString),
    Row(Row),
    /// The field that finds a command on the Keyboard page.
    KeyTools(usize),
    Key(KeyRow),
    /// A title with a control at its end.
    Head(SharedString, Side),
    /// The skins that the scope can have.
    Skins,
    SkinOption(OptionRow),
    /// The built-in themes, or the link to the code that picks one.
    Themes(Option<Link>),
    Part(PartRow),
    /// Shows or hides the colors that follow from the main ones.
    More,
    Share,
    /// The search found nothing.
    Nothing(SharedString),
}

/// "Set by code" with the file that has the code and its line.
pub(super) type Link = (SharedString, ConfigScope, Option<usize>);

impl Item {
    /// The keyboard can stop at it.
    pub fn is_row(&self) -> bool {
        !matches!(
            self,
            Self::Title(_) | Self::Head(..) | Self::Waits | Self::Problem(_) | Self::Nothing(_)
        )
    }

    /// It is of the Appearance page.
    pub fn is_theme(&self) -> bool {
        matches!(
            self,
            Self::Head(..)
                | Self::Skins
                | Self::SkinOption(_)
                | Self::Themes(_)
                | Self::Part(_)
                | Self::More
                | Self::Share
        )
    }
}

pub(super) struct Row {
    /// The path of the setting, or a name that no other row has.
    pub id: &'static str,
    pub name: SharedString,
    pub help: SharedString,
    pub changed: bool,
    /// The setting that Reset takes out.
    pub reset: Option<&'static Setting>,
    pub control: Control,
    pub first: bool,
    pub last: bool,
}

pub(super) enum Control {
    Switch {
        on: bool,
        act: Act,
    },
    Password,
    Field(&'static Setting),
    Choice {
        pick: Pick,
        value: SharedString,
        values: Vec<SharedString>,
    },
    Button(SharedString, Act),
    /// Quiet text that a click follows.
    Link(SharedString, Act),
    Text(SharedString),
    /// Text, then a button.
    State(SharedString, SharedString, Act),
    None,
}

/// What a choice changes.
#[derive(Clone, Copy)]
pub(super) enum Pick {
    Setting(&'static Setting),
    Channel,
}

#[derive(Clone)]
pub(super) enum Act {
    Set(&'static Setting, Option<Value>),
    /// Shows the text of the file at a line.
    Code(ConfigScope, Option<usize>),
    ShowAll,
    ChangePassword,
    Remember(bool),
    Disabled,
    Review,
    StopScripts,
    Internet(bool),
    Docs,
    Check,
    Automatic(bool),
    /// Downloads the newest package.
    Update,
    Restart,
    StopRestart,
    /// Opens the page with the newest package.
    Get,
    InstallTools,
    CopyPath,
}

/// The value of a setting in the scope that shows.
pub(super) enum Shown {
    Text {
        text: String,
        /// The file of the scope sets it.
        own: bool,
        /// The value without the file of the scope.
        base: String,
    },
    /// Code gives it, in the file of the scope and in the line when it is known.
    Code(ConfigScope, Option<usize>),
}

/// What one file says about a setting.
enum Said {
    Nothing,
    Text(String),
    Code(Option<usize>),
}

impl Row {
    pub(super) fn new(
        id: &'static str,
        name: impl Into<SharedString>,
        help: impl Into<SharedString>,
        control: Control,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            help: help.into(),
            changed: false,
            reset: None,
            control,
            first: false,
            last: false,
        }
    }

    pub fn has_control(&self) -> bool {
        !matches!(self.control, Control::Text(_) | Control::None)
    }

    /// The setting whose text field the row has.
    pub fn field(&self) -> Option<&'static str> {
        match self.control {
            Control::Field(setting) => Some(setting.path),
            _ => None,
        }
    }

    pub fn choice(&self) -> Option<(Pick, &[SharedString])> {
        match &self.control {
            Control::Choice { pick, values, .. } => Some((*pick, values)),
            _ => None,
        }
    }
}

impl SettingsView {
    /// What the file of `scope` says about `path`, with the edits that are not written yet.
    /// `None` when the file has settings that the reader cannot see.
    pub(super) fn current(&self, scope: ConfigScope, path: &str) -> Option<Current> {
        let edits = self.edits.iter().rev().filter(|e| e.scope == scope);
        let mut changes = edits.flat_map(|e| e.changes.iter().rev());
        if let Some((_, value)) = changes.find(|(p, _)| p == path) {
            return Some(match value {
                Some(value) => Current::Plain {
                    value: value.clone(),
                    line: 0,
                },
                None => Current::Unset,
            });
        }
        let Some(file) = self.file(scope) else {
            return Some(Current::Unset);
        };
        match file.config.get(path) {
            Current::Unset if is_unclear(file) => None,
            current => Some(current),
        }
    }

    fn said(&self, scope: ConfigScope, setting: &Setting) -> Said {
        let Some(current) = self.current(scope, setting.path) else {
            return Said::Code(None);
        };
        match current {
            Current::Unset => Said::Nothing,
            Current::Code { line } => Said::Code(Some(line)),
            // The call alone turns this one on.
            Current::Plain { .. } if setting.kind == Kind::Switch => Said::Text("on".into()),
            Current::Plain { value, line } => match setting.show(&value) {
                Some(text) => Said::Text(text),
                None => Said::Code(Some(line)),
            },
        }
    }

    pub(super) fn shown(&self, setting: &Setting) -> Shown {
        // A call of `encryption` in the vault takes the place of the one for all vaults.
        let alone = setting.path == LOCK_AFTER && !matches!(self.encryption(), Said::Nothing);
        let base = if self.scope == ConfigScope::Vault && !alone {
            self.said(ConfigScope::Global, setting)
        } else {
            Said::Nothing
        };
        let (text, own, base) = match (self.said(self.scope, setting), base) {
            (Said::Code(line), _) => return Shown::Code(self.scope, line),
            (Said::Nothing, Said::Code(line)) => return Shown::Code(ConfigScope::Global, line),
            (Said::Nothing, Said::Text(base)) => (base.clone(), false, base),
            (Said::Nothing, Said::Nothing) => {
                (setting.default.to_string(), false, setting.default.into())
            }
            (Said::Text(text), Said::Text(base)) => (text, true, base),
            (Said::Text(text), _) => (text, true, setting.default.into()),
        };
        if self.agrees_with_facts(setting, &text) {
            Shown::Text { text, own, base }
        } else {
            Shown::Code(self.scope, None)
        }
    }

    /// The call of `encryption` in the scope that shows.
    fn encryption(&self) -> Said {
        let encryption = setting(ENCRYPTION).expect("it is in the list");
        self.said(self.scope, encryption)
    }

    /// The facts are those of the values that show.
    pub(super) fn knows_facts(&self) -> bool {
        self.scope == ConfigScope::Vault && self.knows_vault_facts()
    }

    /// The facts are those of the open vault as its files are now.
    pub(super) fn knows_vault_facts(&self) -> bool {
        self.open.is_some()
            && self.settled
            && self.edits.is_empty()
            && self.facts.loaded
            && self
                .files
                .as_ref()
                .is_some_and(|f| f.hashes() == self.facts.configs)
            && !self.facts.waits
    }

    /// False when the scripts gave something else than the text of the files says, such as
    /// the value of an extension.
    fn agrees_with_facts(&self, setting: &Setting, text: &str) -> bool {
        if !self.knows_facts() {
            return true;
        }
        let by_code = match setting.path {
            ATTACHMENTS => self.facts.attachments_by_code,
            path => path.starts_with("daily.") && self.facts.daily_by_code,
        };
        !by_code && setting.agrees(text, &self.facts.config)
    }

    /// Secret notes are on in the scope that shows, and if it is the other scope that says so.
    fn secrets(&self) -> (bool, bool) {
        let own = !matches!(self.encryption(), Said::Nothing);
        let encryption = setting(ENCRYPTION).expect("it is in the list");
        let all = self.scope == ConfigScope::Vault
            && matches!(self.said(ConfigScope::Global, encryption), Said::Text(_));
        (own || all, !own && all)
    }

    pub(super) fn make_items(&self, cx: &App) -> Vec<Item> {
        let mut out = Vec::new();
        if self.files.is_none() {
            return out;
        }
        self.add_problems(&mut out);
        let start = out.len();
        for page in Page::ALL {
            if !self.query.is_empty() || page == self.page {
                self.add_page(page, &mut out, cx);
            }
        }
        if out.len() == start && !self.shows_code() {
            let text = match self.query.is_empty() {
                true => "Open a vault to see its scripts.".into(),
                false => format!(
                    "Nothing found for \"{}\"",
                    self.search.read(cx).value().trim()
                ),
            };
            out.push(Item::Nothing(text.into()));
        }
        out
    }

    fn add_problems(&self, out: &mut Vec<Item>) {
        if self.shows_code() {
            // The page says the rest at the line that it is about.
            let file = self.file(self.scope);
            let why = file.and_then(|file| file.text.as_ref().err());
            out.extend(why.map(|why| Item::Problem(why.clone().into())));
            if self.facts.waits && self.scope == ConfigScope::Vault {
                out.push(Item::Waits);
            }
            return;
        }
        let of_file = |scope| {
            let file = self.file(scope)?;
            let refused = file.config.refused.as_ref().map(|why| &why.0);
            file.text.as_ref().err().or(refused)
        };
        if let Some(why) = of_file(self.scope) {
            out.push(Item::Problem(why.clone().into()));
        }
        if self.scope == ConfigScope::Vault {
            if let Some(why) = of_file(ConfigScope::Global) {
                out.push(Item::Problem(format!("All vaults: {why}").into()));
            }
            if out.is_empty()
                && let Some(why) = &self.facts.problem
            {
                out.push(Item::Problem(why.clone().into()));
            }
        }
        let by_scripts = self.page != Page::Scripts && self.page != Page::About;
        if self.facts.waits && self.scope == ConfigScope::Vault && by_scripts {
            out.push(Item::Waits);
        }
    }

    fn add_page(&self, page: Page, out: &mut Vec<Item>, cx: &App) {
        let settings = |section: &'static str| {
            let of = SETTINGS
                .iter()
                .filter(move |s| s.page == page && s.section == section);
            of.filter_map(|s| self.setting_row(s)).collect::<Vec<_>>()
        };
        match page {
            Page::Appearance => self.add_appearance(out),
            Page::Notes => {
                for section in ["Daily note", "Files"] {
                    self.add_group(page, section, settings(section), out);
                }
            }
            Page::Secret => {
                use rnote_core::config::PasswordSource;
                let mut rows = settings("");
                let source = self.facts.config.password.as_ref().filter(|source| {
                    self.scope == ConfigScope::Vault
                        || !matches!(source, PasswordSource::Vault { .. })
                });
                if source.is_none() {
                    self.add_group(page, "", std::mem::take(&mut rows), out);
                }
                if let Some(source) = source {
                    let scope = match source {
                        PasswordSource::Vault { .. } => ConfigScope::Vault,
                        _ => ConfigScope::Global,
                    };
                    let help = match source {
                        PasswordSource::Command { .. } | PasswordSource::Vault { .. } => {
                            format!(
                                "Comes from {}, set in config.ts",
                                crate::vault::remember::source_name(source)
                            )
                        }
                        _ => "Comes from config.ts".into(),
                    };
                    rows.push(Row::new(
                        rnote_client::script::settings::PASSWORD,
                        "Main password",
                        help,
                        Control::Button("Open config.ts".into(), Act::Code(scope, None)),
                    ));
                } else if self.open.is_some() && self.facts.config.lock_after_ms.is_some() {
                    let password = Row::new(
                        "password",
                        "Password",
                        "Opens each secret note that has no password of its own.",
                        Control::Button("Change...".into(), Act::ChangePassword),
                    );
                    rows.push(password);
                }
                if self.scope == ConfigScope::Vault
                    && let Some(open) = &self.open
                {
                    self.remember_rows(&open.vault.read(cx).remember, &mut rows);
                }
                let title = if source.is_some() {
                    ""
                } else {
                    "Main password"
                };
                self.add_group(page, title, rows, out);
            }
            Page::Agents => {
                if self.open.is_some() {
                    self.add_group(page, "Connected now", self.agent_rows(), out);
                }
                let section = "What agents may do";
                let mut rows = settings(section);
                rows.push(self.rules_row());
                self.add_group(page, section, rows, out);
            }
            Page::Keyboard => self.add_keys(out, cx),
            Page::Scripts => {
                if self.open.is_some() {
                    self.add_group(page, ON_THIS, self.script_rows(), out);
                }
            }
            Page::Code if self.query.is_empty() => {}
            Page::Code => {
                let text = Row::new(
                    "code",
                    EXT_CONFIG_FILE,
                    "The text of all settings, with your own code.",
                    Control::Link("Open Configuration".into(), Act::Code(self.scope, None)),
                );
                self.add_group(page, "", vec![text], out);
            }
            Page::About => {
                let about = Row::new(
                    "about",
                    crate::version(),
                    "A native app for Markdown notes.",
                    Control::Button("Open the docs".into(), Act::Docs),
                );
                self.add_group(page, "", vec![about], out);
                self.add_group(page, "Updates", update_rows(cx), out);
                self.add_group(page, "Terminal", vec![tools_row()], out);
            }
        }
    }

    /// Adds the rows that the search finds, under their title.
    fn add_group(
        &self,
        page: Page,
        section: &'static str,
        mut rows: Vec<Row>,
        out: &mut Vec<Item>,
    ) {
        let query = self.query.as_str();
        rows.retain(|row| {
            let of_page = || {
                [&row.name, &row.help]
                    .iter()
                    .any(|text| text.to_lowercase().contains(query))
                    || section.to_lowercase().contains(query)
                    || page.title().to_lowercase().contains(query)
            };
            query.is_empty()
                || match setting(row.id) {
                    Some(setting) => setting.matches(query),
                    None => of_page(),
                }
        });
        let Some(first) = rows.first_mut() else {
            return;
        };
        first.first = true;
        if let Some(last) = rows.last_mut() {
            last.last = true;
        }
        out.extend(self.title(page, section).map(Item::Title));
        out.extend(rows.into_iter().map(Item::Row));
    }

    /// The title over a group. In the results it says the page too.
    pub(super) fn title(&self, page: Page, section: &'static str) -> Option<SharedString> {
        match (self.query.is_empty(), section) {
            (true, "") => None,
            (true, section) => Some(section.into()),
            (false, "") => Some(page.title().into()),
            (false, section) => Some(format!("{} / {section}", page.title()).into()),
        }
    }

    /// `None` for a setting that means nothing now.
    fn setting_row(&self, setting: &'static Setting) -> Option<Row> {
        let row = |control| Row::new(setting.path, setting.name, setting.help, control);
        if setting.path == HIDE {
            return Some(self.hide_row(setting));
        }
        let (secrets, for_all) = self.secrets();
        if setting.path == LOCK_AFTER && !secrets {
            return None;
        }
        if setting.kind == Kind::Switch && for_all {
            let link = Control::Link("On in All vaults".into(), Act::ShowAll);
            return Some(row(link));
        }
        let (text, own, base) = match self.shown(setting) {
            Shown::Text { text, own, base } => (text, own, base),
            Shown::Code(scope, line) => return Some(row(self.code_link(scope, line))),
        };
        let control = match setting.kind {
            Kind::Switch => {
                let value = (!own).then(|| Value::Object(Map::new()));
                return Some(row(Control::Switch {
                    on: own,
                    act: Act::Set(setting, value),
                }));
            }
            Kind::Choice(all) => {
                let mut values: Vec<SharedString> = all.iter().map(|v| (*v).into()).collect();
                let value = SharedString::from(&text);
                if !values.contains(&value) {
                    values.insert(0, value.clone());
                }
                Control::Choice {
                    pick: Pick::Setting(setting),
                    value,
                    values,
                }
            }
            Kind::Text { .. } | Kind::Folders => Control::Field(setting),
        };
        let changed = own && text != base;
        Some(Row {
            changed,
            reset: changed.then_some(setting),
            ..row(control)
        })
    }

    fn code_link(&self, scope: ConfigScope, line: Option<usize>) -> Control {
        Control::Link(self.code_text(scope, line), Act::Code(scope, line))
    }

    pub(super) fn code_text(&self, scope: ConfigScope, line: Option<usize>) -> SharedString {
        let mut text = String::from("Set by code");
        if scope != self.scope {
            text.push_str(" in All vaults");
        }
        if let Some(line) = line {
            text.push_str(&format!(", line {line}"));
        }
        text.into()
    }

    /// The calls of the file of `scope` with one of these names.
    fn calls<'a>(
        &'a self,
        scope: ConfigScope,
        names: &'a [&str],
    ) -> impl Iterator<Item = &'a Call> {
        let file = self.file(scope).into_iter();
        file.flat_map(|file| &file.config.calls)
            .filter(|call| names.contains(&call.name.as_str()))
    }

    fn hide_row(&self, setting: &'static Setting) -> Row {
        let vault = self.scope == ConfigScope::Vault;
        let folders: Vec<String> =
            if vault && self.settled && self.facts.loaded && !self.facts.waits {
                self.facts.hidden.clone()
            } else {
                let own = self.calls(self.scope, &[HIDE]);
                let all = vault.then(|| self.calls(ConfigScope::Global, &[HIDE]));
                let texts = all.into_iter().flatten().chain(own).flat_map(|call| {
                    let values = match &call.found {
                        Found::Values(values) => values.as_slice(),
                        _ => &[],
                    };
                    values.iter().filter_map(Value::as_str)
                });
                texts.map(|f| f.trim_matches('/').to_string()).collect()
            };
        let folders = folders.join(", ");
        let mut own = self.calls(self.scope, &[HIDE]);
        let by_code = match (own.next(), own.last()) {
            (Some(_), Some(last)) => Some(last.line),
            (Some(one), None) if !matches!(one.found, Found::Values(_)) => Some(one.line),
            _ => None,
        };
        let (help, control) = match by_code {
            Some(line) if folders.is_empty() => {
                (setting.help.into(), self.code_link(self.scope, Some(line)))
            }
            Some(line) => (
                format!("Agents cannot see {folders}."),
                self.code_link(self.scope, Some(line)),
            ),
            None if folders.is_empty() => (setting.help.into(), Control::Text("None".into())),
            None => (setting.help.into(), Control::Text(folders.into())),
        };
        Row::new(setting.path, setting.name, help, control)
    }

    fn rules_row(&self) -> Row {
        let mut rules = self.calls(self.scope, &["allow", "check", "guard", "stamp"]);
        let first = rules.next().map(|rule| rule.line);
        let text = match (first, rules.count()) {
            (None, _) => "No rules yet. Write one".to_string(),
            (Some(line), 0) => format!("1 rule, line {line}"),
            (Some(line), more) => format!("{} rules, line {line}", more + 1),
        };
        Row::new(
            "rules",
            "Your rules",
            "Checks that run before an agent changes a note.",
            Control::Link(text.into(), Act::Code(self.scope, first)),
        )
    }

    fn agent_rows(&self) -> Vec<Row> {
        if self.agents.is_empty() {
            return vec![Row::new(
                "agent",
                "No agent",
                "An agent shows here while it is connected to rnote.",
                Control::None,
            )];
        }
        let row = |name: &String| {
            let help = "Reads and changes notes.";
            Row::new("agent", agent_name(name), help, Control::None)
        };
        self.agents.iter().map(row).collect()
    }

    fn script_rows(&self) -> Vec<Row> {
        let Some(files) = &self.files else {
            return Vec::new();
        };
        let control = if self.facts.waits {
            Control::State("Not allowed".into(), "Review...".into(), Act::Review)
        } else if self.facts.runs {
            let state = match files.always {
                true => "Always allowed",
                false => "Allowed",
            };
            Control::State(state.into(), "Stop".into(), Act::StopScripts)
        } else {
            Control::Text("No scripts".into())
        };
        vec![
            Row::new(
                "scripts",
                "Scripts of this vault",
                "They can read and change your notes.",
                control,
            ),
            Row::new(
                "internet",
                "Internet",
                "Lets the scripts of this vault use the internet.",
                Control::Switch {
                    on: files.network,
                    act: Act::Internet(!files.network),
                },
            ),
        ]
    }
}

/// The file has settings that the reader cannot see.
fn is_unclear(file: &ConfigText) -> bool {
    file.text.is_err() || file.config.refused.is_some()
}

fn update_rows(cx: &App) -> Vec<Row> {
    let Some(this) = updates::this(cx) else {
        return vec![Row::new(
            "updates",
            "Newer versions",
            "This rnote is not a package from GitHub, so it does not look for a newer one.",
            Control::Button("See the packages".into(), Act::Get),
        )];
    };
    let check = |text: &'static str| Control::Button(text.into(), Act::Check);
    let channel = updates::channel(cx);
    let (name, help, control) = match updates::said(cx) {
        updates::Said::NotAsked => (
            "Newer versions".into(),
            "rnote has not looked yet.".into(),
            check("Check now"),
        ),
        updates::Said::Asking => (
            "Newer versions".into(),
            "Asks GitHub...".into(),
            Control::None,
        ),
        updates::Said::Failed => (
            "No answer from GitHub".into(),
            "Is this computer online?".into(),
            check("Try again"),
        ),
        updates::Said::NoneYet => (
            format!("No {} version yet", channel.name().to_lowercase()),
            "The channel has no package now.".into(),
            check("Check now"),
        ),
        updates::Said::Newer(new) => (
            format!("There is a newer {} version", channel.name().to_lowercase()),
            format!("{}. You have {}.", new.short(), this.short()),
            match updates::can_update(cx) {
                true => Control::Button("Update".into(), Act::Update),
                false => Control::Button("Get it".into(), Act::Get),
            },
        ),
        updates::Said::Getting => (
            "Downloading the new version".into(),
            updates::newer(cx).map_or(String::new(), |new| new.short()),
            Control::None,
        ),
        updates::Said::NotUpdated(why) => (
            "rnote was not updated".into(),
            format!("You still have the old version, because {why}."),
            Control::Button(
                "Try again".into(),
                match updates::ready(cx) {
                    Some(_) => Act::Restart,
                    None => Act::Update,
                },
            ),
        ),
        updates::Said::Ready(new) => (
            "A new version is ready".into(),
            format!("{}. You have {}.", new.short(), this.short()),
            Control::Button("Restart to update".into(), Act::Restart),
        ),
        updates::Said::Restarting => (
            "Restarting to update".into(),
            "Your tabs come back.".into(),
            Control::Button("Cancel".into(), Act::StopRestart),
        ),
        updates::Said::Current { is_ahead: false } => (
            "rnote is up to date".into(),
            checked(cx),
            check("Check now"),
        ),
        updates::Said::Current { is_ahead: true } => (
            format!(
                "Newer than the last {} version",
                channel.name().to_lowercase()
            ),
            checked(cx),
            check("Check now"),
        ),
    };
    let is_new = updates::has_news(cx);
    vec![
        Row {
            changed: is_new,
            ..Row::new("updates", name, help, control)
        },
        Row::new(
            "updates-automatic",
            "Update automatically",
            "Looks once a day. You choose when to restart. It sends nothing about you or your notes.",
            Control::Switch {
                on: updates::kept(cx).automatic,
                act: Act::Automatic(!updates::kept(cx).automatic),
            },
        ),
        Row::new(
            "updates-channel",
            "Channel",
            "Stable has a version number. Nightly is new each day.",
            Control::Choice {
                pick: Pick::Channel,
                value: channel.name().into(),
                values: Channel::ALL.map(|c| c.name().into()).into(),
            },
        ),
    ]
}

fn checked(cx: &App) -> String {
    match updates::age(cx) {
        0 => "Checked less than an hour ago.".into(),
        1 => "Checked an hour ago.".into(),
        hours @ 2..48 => format!("Checked {hours} hours ago."),
        hours => format!("Checked {} days ago.", hours / 24),
    }
}

fn tools_row() -> Row {
    let row = |help: String, control| Row::new("tools", "Command line tools", help, control);
    let Some(tools) = Tools::here() else {
        return row("They are beside the app.".into(), Control::None);
    };
    match tools.state() {
        State::OnPath(folder) => row(
            format!("rnote and rnote-mcp are in {}.", folder.display()),
            Control::None,
        ),
        State::Linked { is_on_path: true } => row(
            "rnote and rnote-mcp are in ~/.local/bin.".into(),
            Control::None,
        ),
        State::Linked { is_on_path: false } => row(
            "In ~/.local/bin. If the terminal does not find rnote, add this line to its profile."
                .into(),
            Control::Button("Copy the line".into(), Act::CopyPath),
        ),
        State::Missing => row(
            "Links rnote and rnote-mcp of this version in ~/.local/bin, for you and your agents."
                .into(),
            Control::Button("Install".into(), Act::InstallTools),
        ),
        State::Taken(file) => row(
            format!("{} is another file. Move it first.", file.display()),
            Control::None,
        ),
        State::Away => row("Move rnote to Applications first.".into(), Control::None),
    }
}
