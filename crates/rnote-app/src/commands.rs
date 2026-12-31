//! The one list of commands: what Cmd+K, the menus, the Keyboard page and the keys read.

use std::any::TypeId;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

use gpui_kit::component::input;
use gpui_kit::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction, OperatingSystem,
    OsAction,
};

use crate::actions::*;
use crate::editor::{EDITOR_CONTEXT, Format, MoveItem, OwnNote, PastePlain, Zoom};

/// The key context of the Files tree.
pub const TREE: &str = "Tree";

/// The name of the command that shows a file in the program of the system for files.
pub const SHOW_IN_FILES: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in File Manager"
};

/// One command.
pub struct Row {
    /// Its name in Cmd+K and on the Keyboard page.
    pub name: &'static str,
    pub action: fn() -> Box<dyn Action>,
    pub keys: &'static [&'static str],
    /// The keys off macOS, where these are taken or not usual.
    others: Option<&'static [&'static str]>,
    /// The key context its keys work in; none is the whole window.
    pub context: Option<&'static str>,
    /// Its places in the menu bar.
    pub menu: Option<Place>,
    /// More words that find it in Cmd+K.
    pub words: &'static str,
    pub when: When,
    pub listed: Listed,
    /// Its name in `keys(...)` of `config.ts` and in `press` of a skin. A command that gives a
    /// vault more rights has none, as a skin could hide it under other words.
    pub script: Option<&'static str>,
}

/// Where a command shows besides the menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listed {
    /// Cmd+K and the Keyboard page.
    Finder,
    /// The Keyboard page alone.
    Keys,
    Nowhere,
}

/// What must be there for a command to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Always,
    /// An open vault.
    Vault,
    /// A tab, the settings or the finder.
    Close,
    Tab,
    /// Two tabs in the pane.
    Tabs,
    /// A file of the vault in the open tab.
    File,
    /// A note in a text editor.
    Editor,
    /// The open tab is a note or shows something of one.
    Note,
    Suggestion,
    Back,
    Forward,
    /// Encryption is on.
    Encryption,
    /// Encryption is on and the open tab is a plain note.
    Plain,
    /// Encryption is on and the open tab is an unlocked secret note.
    Unlocked,
    /// Encryption is on and the open tab can hold a secret part.
    Secretable,
    /// A secret note or part is open.
    CanLock,
    /// A bottom panel of an extension.
    Drawer,
    /// The config uses a skin.
    Skin,
    /// What has the keyboard decides.
    Focus,
}

impl When {
    pub const ALL: [When; 19] = [
        When::Always,
        When::Vault,
        When::Close,
        When::Tab,
        When::Tabs,
        When::File,
        When::Editor,
        When::Note,
        When::Suggestion,
        When::Back,
        When::Forward,
        When::Encryption,
        When::Plain,
        When::Unlocked,
        When::Secretable,
        When::CanLock,
        When::Drawer,
        When::Skin,
        When::Focus,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Rnote,
    File,
    Edit,
    Format,
    View,
    Window,
    Help,
}

impl Bar {
    pub const ALL: [Bar; 7] = [
        Bar::Rnote,
        Bar::File,
        Bar::Edit,
        Bar::Format,
        Bar::View,
        Bar::Window,
        Bar::Help,
    ];

    /// AppKit puts the list of windows in the menu named "Window".
    pub fn title(self) -> &'static str {
        match self {
            Bar::Rnote => "rnote",
            Bar::File => "File",
            Bar::Edit => "Edit",
            Bar::Format => "Format",
            Bar::View => "View",
            Bar::Window => "Window",
            Bar::Help => "Help",
        }
    }
}

/// A place in the menu bar.
#[derive(Clone, Copy)]
pub struct Place {
    pub bar: Bar,
    /// A line is between two groups. The items of a group keep the order of the list.
    pub group: u8,
    pub title: &'static str,
    /// The submenu that holds it.
    pub sub: Option<&'static str>,
    /// The title while this shows.
    pub on: Option<(Toggle, &'static str)>,
    /// The item is a submenu with these in it.
    pub list: Option<List>,
    pub os: Option<OsAction>,
}

/// A state that changes the words of a menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Sidebar,
    RightPanel,
    Source,
    /// The skin of the config is off.
    NoSkin,
    FullScreen,
}

/// A submenu whose items come from elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Templates,
    Recent,
    #[cfg(target_os = "macos")]
    Services,
}

const fn row(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    Row {
        name,
        action,
        keys: &[],
        others: None,
        context: None,
        menu: None,
        words: "",
        when: When::Vault,
        listed: Listed::Finder,
        script: None,
    }
}

/// A command of the text editor, in the menus and on the Keyboard page.
const fn edit(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    let row = row(name, action).when(When::Focus).listed(Listed::Keys);
    row.within(EDITOR_CONTEXT)
}

/// A key of the Files tree.
const fn tree(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    let row = row(name, action).when(When::Focus).listed(Listed::Nowhere);
    row.within(TREE)
}

impl Row {
    const fn keys(mut self, keys: &'static [&'static str]) -> Row {
        self.keys = keys;
        self
    }

    const fn elsewhere(mut self, keys: &'static [&'static str]) -> Row {
        self.others = Some(keys);
        self
    }

    /// The keys on the system of `cx`. `secondary` is Cmd on macOS and Ctrl elsewhere.
    pub fn keys_on(&self, cx: &App) -> &'static [&'static str] {
        let others = self.others.filter(|_| !cx.platform_info().is_mac());
        others.unwrap_or(self.keys)
    }

    const fn within(mut self, context: &'static str) -> Row {
        self.context = Some(context);
        self
    }

    const fn at(mut self, bar: Bar, group: u8, title: &'static str) -> Row {
        self.menu = Some(Place {
            bar,
            group,
            title,
            sub: None,
            on: None,
            list: None,
            os: None,
        });
        self
    }

    const fn under(mut self, sub: &'static str) -> Row {
        if let Some(place) = &mut self.menu {
            place.sub = Some(sub);
        }
        self
    }

    const fn while_on(mut self, toggle: Toggle, title: &'static str) -> Row {
        if let Some(place) = &mut self.menu {
            place.on = Some((toggle, title));
        }
        self
    }

    const fn list(mut self, list: List) -> Row {
        if let Some(place) = &mut self.menu {
            place.list = Some(list);
        }
        self.listed = Listed::Nowhere;
        self
    }

    const fn os(mut self, os: OsAction) -> Row {
        if let Some(place) = &mut self.menu {
            place.os = Some(os);
        }
        self
    }

    const fn words(mut self, words: &'static str) -> Row {
        self.words = words;
        self
    }

    const fn when(mut self, when: When) -> Row {
        self.when = when;
        self
    }

    const fn listed(mut self, listed: Listed) -> Row {
        self.listed = listed;
        self
    }

    const fn script(mut self, script: &'static str) -> Row {
        self.script = Some(script);
        self
    }

    /// What Cmd+K searches besides the name.
    pub fn search_words(&self) -> String {
        let title = self.menu.map_or("", |place| place.title);
        format!("{title} {}", self.words).trim().to_string()
    }
}

macro_rules! act {
    ($action:expr) => {
        || Box::new($action) as Box<dyn Action>
    };
}

/// Every command, in the order of the menus and of the Keyboard page.
pub static COMMANDS: &[Row] = &[
    row("Open anything", act!(OpenFinder))
        .keys(&["secondary-k"])
        .at(Bar::View, 1, "Commands...")
        .listed(Listed::Keys)
        .script("open-finder"),
    // File
    row("New note", act!(NewNote))
        .keys(&["secondary-n"])
        .at(Bar::File, 0, "New Note")
        .script("new-note"),
    row("New secret note", act!(NewSecretNote))
        .at(Bar::File, 0, "New Secret Note")
        .when(When::Encryption)
        .script("new-secret-note"),
    row("New Board", act!(NewBoard))
        .at(Bar::File, 0, "New Board")
        .script("new-board"),
    row("New from template", act!(NoAction))
        .at(Bar::File, 0, "New from Template")
        .list(List::Templates),
    row("Open Daily Note", act!(OpenDailyNote))
        .keys(&["secondary-alt-t"])
        .elsewhere(&["ctrl-shift-d"])
        .at(Bar::File, 0, "Today's Note")
        .script("open-daily-note"),
    row("New window", act!(NewWindow))
        .keys(&["secondary-shift-n"])
        .at(Bar::File, 1, "New Window")
        .when(When::Always)
        .script("new-window"),
    row("Open vault", act!(OpenVault))
        .keys(&["secondary-o"])
        .at(Bar::File, 1, "Open Vault...")
        .when(When::Always)
        .script("open-vault"),
    row("Open recent vault", act!(OpenRecent(0)))
        .at(Bar::File, 1, "Open Recent Vault")
        .when(When::Always)
        .list(List::Recent),
    row("Close vault", act!(CloseVault))
        .at(Bar::File, 1, "Close Vault")
        .script("close-vault"),
    row("Close tab", act!(CloseTab))
        .keys(&["secondary-w"])
        .at(Bar::File, 2, "Close Tab")
        .when(When::Close)
        .script("close-tab"),
    row("Close window", act!(CloseWindow))
        .keys(&["secondary-shift-w"])
        .at(Bar::File, 2, "Close Window")
        .when(When::Always)
        .script("close-window"),
    row("Rename note", act!(RenameFile))
        .at(Bar::File, 3, "Rename...")
        .words("file")
        .when(When::File)
        .script("rename-note"),
    row("Move note", act!(MoveFile))
        .at(Bar::File, 3, "Move To...")
        .words("file")
        .when(When::File)
        .script("move-note"),
    row(SHOW_IN_FILES, act!(ShowInFinder))
        .at(Bar::File, 3, SHOW_IN_FILES)
        .words("reveal file folder finder")
        .when(When::File)
        .script("show-in-files"),
    row("Move file to Trash", act!(TrashFile))
        .at(Bar::File, 4, "Move to Trash...")
        .words("delete remove note")
        .when(When::File)
        .script("trash-note"),
    row("Import Canvas or Excalidraw", act!(ImportBoard)).script("import-board"),
    // Edit
    edit("Undo", act!(input::Undo))
        .keys(&["secondary-z"])
        .at(Bar::Edit, 0, "Undo")
        .os(OsAction::Undo),
    edit("Redo", act!(input::Redo))
        .keys(&["secondary-shift-z"])
        .elsewhere(&["ctrl-shift-z", "ctrl-y"])
        .at(Bar::Edit, 0, "Redo")
        .os(OsAction::Redo),
    edit("Cut", act!(input::Cut))
        .keys(&["secondary-x"])
        .at(Bar::Edit, 1, "Cut")
        .os(OsAction::Cut),
    edit("Copy", act!(input::Copy))
        .keys(&["secondary-c"])
        .at(Bar::Edit, 1, "Copy")
        .os(OsAction::Copy),
    edit("Paste", act!(input::Paste))
        .keys(&["secondary-v"])
        .at(Bar::Edit, 1, "Paste")
        .os(OsAction::Paste),
    edit("Paste as plain text", act!(PastePlain))
        .keys(&["secondary-shift-v"])
        .at(Bar::Edit, 1, "Paste as Plain Text")
        .script("paste-plain"),
    edit("Select all", act!(input::SelectAll))
        .keys(&["secondary-a"])
        .at(Bar::Edit, 1, "Select All")
        .os(OsAction::SelectAll),
    edit("Find in note", act!(input::Search))
        .keys(&["secondary-f"])
        .at(Bar::Edit, 2, "Find in Note...")
        .script("find-in-note"),
    row("Search in Vault", act!(OpenSearch))
        .keys(&["secondary-shift-f"])
        .at(Bar::Edit, 2, "Find in All Notes...")
        .script("open-search"),
    // Format
    edit("Bold", act!(Format::Bold))
        .keys(&["secondary-b"])
        .at(Bar::Format, 0, "Bold")
        .script("bold"),
    edit("Italic", act!(Format::Italic))
        .keys(&["secondary-i"])
        .at(Bar::Format, 0, "Italic")
        .script("italic"),
    edit("Strikethrough", act!(Format::Strike))
        .keys(&["secondary-shift-x"])
        .at(Bar::Format, 0, "Strikethrough")
        .script("strikethrough"),
    edit("Highlight", act!(Format::Highlight))
        .keys(&["secondary-shift-h"])
        .at(Bar::Format, 0, "Highlight")
        .script("highlight"),
    edit("Code", act!(Format::Code))
        .keys(&["secondary-e"])
        .at(Bar::Format, 0, "Code")
        .script("code"),
    edit("Link", act!(Format::Link))
        .keys(&["secondary-shift-k"])
        .at(Bar::Format, 0, "Link...")
        .script("link"),
    heading("Heading 1", act!(Format::Heading(1))),
    heading("Heading 2", act!(Format::Heading(2))),
    heading("Heading 3", act!(Format::Heading(3))),
    heading("Heading 4", act!(Format::Heading(4))),
    heading("Heading 5", act!(Format::Heading(5))),
    heading("Heading 6", act!(Format::Heading(6))),
    heading("No Heading", act!(Format::Heading(0))),
    edit("Bullet list", act!(Format::Bullets))
        .at(Bar::Format, 1, "Bullet List")
        .under("List")
        .listed(Listed::Nowhere),
    edit("Numbered list", act!(Format::Numbers))
        .at(Bar::Format, 1, "Numbered List")
        .under("List")
        .listed(Listed::Nowhere),
    edit("Move list item up", act!(MoveItem::Up))
        .keys(&["ctrl-cmd-up"])
        .elsewhere(&["ctrl-shift-up"])
        .at(Bar::Format, 1, "Move Item Up")
        .under("List")
        .script("move-item-up"),
    edit("Move list item down", act!(MoveItem::Down))
        .keys(&["ctrl-cmd-down"])
        .elsewhere(&["ctrl-shift-down"])
        .at(Bar::Format, 1, "Move Item Down")
        .under("List")
        .script("move-item-down"),
    edit("Zoom in to list item", act!(Zoom::In))
        .keys(&["secondary-."])
        .at(Bar::Format, 1, "Zoom In to Item")
        .under("List")
        .script("zoom-in-item"),
    edit("Zoom out of list item", act!(Zoom::Out))
        .keys(&["secondary-shift-."])
        .at(Bar::Format, 1, "Zoom Out of Item")
        .under("List")
        .script("zoom-out-item"),
    edit("Move to its own note", act!(OwnNote::Move))
        .at(Bar::Format, 1, "Move to Its Own Note...")
        .script("move-to-own-note"),
    edit("Bring back into this note", act!(OwnNote::BringBack))
        .at(Bar::Format, 1, "Bring Back Into This Note")
        .script("bring-back-note"),
    edit("Task", act!(Format::Task))
        .keys(&["secondary-enter"])
        .at(Bar::Format, 1, "Task")
        .script("task"),
    edit("Quote", act!(Format::Quote))
        .at(Bar::Format, 1, "Quote")
        .listed(Listed::Nowhere),
    edit("Insert table", act!(Format::Block("table")))
        .at(Bar::Format, 2, "Insert Table")
        .listed(Listed::Nowhere),
    block("Callout", act!(Format::Block("callout"))),
    block("Code Block", act!(Format::Block("code"))),
    block("Math Block", act!(Format::Block("math"))),
    block("Mermaid Diagram", act!(Format::Block("mermaid"))),
    block("Query Table", act!(Format::Block("query"))),
    block("Typst Block", act!(Format::Block("typst"))),
    block("Divider", act!(Format::Block("divider"))),
    row("Make secret", act!(MakeSecret))
        .at(Bar::Format, 2, "Make Part Secret")
        .when(When::Secretable)
        .script("make-secret"),
    // View
    row("Toggle Sidebar", act!(ToggleSidebar))
        .keys(&["secondary-shift-s"])
        .at(Bar::View, 0, "Show Sidebar")
        .while_on(Toggle::Sidebar, "Hide Sidebar")
        .listed(Listed::Keys)
        .script("toggle-sidebar"),
    row("Toggle Right Panel", act!(ToggleRightPanel))
        .keys(&["secondary-alt-\\"])
        .at(Bar::View, 0, "Show Right Panel")
        .while_on(Toggle::RightPanel, "Hide Right Panel")
        .script("toggle-right-panel"),
    row("Toggle Source Mode", act!(ToggleSourceMode))
        .keys(&["secondary-shift-e"])
        .at(Bar::View, 0, "Show Markdown Source")
        .while_on(Toggle::Source, "Hide Markdown Source")
        .when(When::Editor)
        .script("toggle-source-mode"),
    row("Open Graph View", act!(OpenGraph))
        .keys(&["secondary-alt-g"])
        .at(Bar::View, 1, "Graph")
        .script("open-graph"),
    row("Open Tasks", act!(OpenTasks))
        .keys(&["secondary-shift-t"])
        .at(Bar::View, 1, "Tasks")
        .listed(Listed::Keys)
        .script("open-tasks"),
    row("Open Note History", act!(OpenHistory))
        .at(Bar::View, 1, "Note History")
        .when(When::Note)
        .script("open-history"),
    row("Open pages", act!(OpenPages))
        .keys(&["secondary-shift-p"])
        .at(Bar::File, 3, "Pages and PDF...")
        .words("pdf export print paper")
        .when(When::Note)
        .script("open-pages"),
    row("Back", act!(GoBack))
        .keys(&["secondary-["])
        .elsewhere(&["alt-left"])
        .at(Bar::View, 2, "Back")
        .when(When::Back)
        .script("go-back"),
    row("Forward", act!(GoForward))
        .keys(&["secondary-]"])
        .elsewhere(&["alt-right"])
        .at(Bar::View, 2, "Forward")
        .when(When::Forward)
        .script("go-forward"),
    row("Split right", act!(SplitRight))
        .keys(&["secondary-\\"])
        .at(Bar::View, 3, "Split Right")
        .script("split-right"),
    row("Split down", act!(SplitDown))
        .keys(&["secondary-shift-\\"])
        .at(Bar::View, 3, "Split Down")
        .script("split-down"),
    row("Bigger text", act!(BiggerText))
        .keys(&["secondary-+", "secondary-="])
        .at(Bar::View, 4, "Bigger Text")
        .words("zoom in font size")
        .when(When::Always)
        .script("bigger-text"),
    row("Smaller text", act!(SmallerText))
        .keys(&["secondary--"])
        .at(Bar::View, 4, "Smaller Text")
        .words("zoom out font size")
        .when(When::Always)
        .script("smaller-text"),
    row("Actual text size", act!(ActualSize))
        .keys(&["secondary-0"])
        .at(Bar::View, 4, "Actual Size")
        .words("reset zoom font")
        .when(When::Always)
        .script("actual-text-size"),
    row("Turn the skin off or on", act!(ToggleSkin))
        .at(Bar::View, 4, "Turn Off Skin")
        .while_on(Toggle::NoSkin, "Turn On Skin")
        .words("theme look normal")
        .when(When::Skin)
        .script("toggle-skin"),
    row("Lock secret notes", act!(LockSecretNotes))
        .at(Bar::View, 5, "Lock Secret Notes")
        .when(When::CanLock)
        .script("lock-secret-notes"),
    row("Full screen", act!(ToggleFullScreen))
        .keys(&["ctrl-secondary-f"])
        .elsewhere(&["f11"])
        .at(Bar::View, 5, "Enter Full Screen")
        .while_on(Toggle::FullScreen, "Exit Full Screen")
        .when(When::Always)
        .script("full-screen"),
    // Window
    row("Minimize window", act!(MinimizeWindow))
        .keys(&["secondary-m"])
        .at(Bar::Window, 0, "Minimize")
        .when(When::Always)
        .script("minimize-window"),
    row("Zoom window", act!(ZoomWindow))
        .at(Bar::Window, 0, "Zoom")
        .words("maximize")
        .when(When::Always)
        .script("zoom-window"),
    row("Next tab", act!(NextTab))
        .at(Bar::Window, 1, "Next Tab")
        .when(When::Tabs)
        .script("next-tab"),
    row("Previous tab", act!(PreviousTab))
        .at(Bar::Window, 1, "Previous Tab")
        .when(When::Tabs)
        .script("previous-tab"),
    #[cfg(target_os = "macos")]
    row("Bring all windows to front", act!(BringAllToFront))
        .at(Bar::Window, 2, "Bring All to Front")
        .when(When::Always)
        .listed(Listed::Nowhere),
    // No menu
    row("Move tab to new window", act!(MoveTabToWindow))
        .when(When::Tab)
        .script("move-tab-to-window"),
    row("Apply Agent Suggestion", act!(ApplyHeldEdit))
        .keys(&["secondary-alt-j"])
        .when(When::Suggestion),
    row("Insert Template", act!(InsertTemplate))
        .when(When::Editor)
        .script("insert-template"),
    row("Encrypt note", act!(NotePassword))
        .when(When::Plain)
        .script("encrypt-note"),
    row("Change note password", act!(NotePassword)).when(When::Unlocked),
    row("Change main password", act!(ChangeMainPassword))
        .when(When::Encryption)
        .script("change-main-password"),
    row("Refresh paper notes", act!(RefreshPaperNotes)).script("refresh-paper-notes"),
    row("Copy paper's PDF into the vault", act!(CopyPaperPdf)).script("copy-paper-pdf"),
    row("Toggle Vault Rail", act!(ToggleVaultRail))
        .when(When::Always)
        .script("toggle-vault-bar"),
    row("Toggle Bottom Panel", act!(ToggleBottomPanel))
        .when(When::Drawer)
        .script("toggle-bottom-panel"),
    // rnote
    #[cfg(target_os = "macos")]
    row("About rnote", act!(About))
        .at(Bar::Rnote, 0, "About rnote")
        .when(When::Always)
        .listed(Listed::Nowhere),
    row("Check for updates", act!(CheckUpdates))
        .at(Bar::Rnote, 0, "Check for Updates...")
        .words("version newer upgrade")
        .when(When::Always)
        .script("check-for-updates"),
    row("Settings", act!(ToggleSettings))
        .keys(&["secondary-,"])
        .at(Bar::Rnote, 1, "Settings...")
        .words("preferences options")
        .when(When::Always)
        .script("toggle-settings"),
    row("Open Config", act!(OpenVaultConfig))
        .at(Bar::Rnote, 1, "Open Configuration")
        .words("config.ts")
        .script("open-config"),
    #[cfg(target_os = "macos")]
    row("Services", act!(NoAction))
        .at(Bar::Rnote, 2, "Services")
        .list(List::Services),
    #[cfg(target_os = "macos")]
    row("Hide rnote", act!(Hide))
        .keys(&["cmd-h"])
        .at(Bar::Rnote, 3, "Hide rnote")
        .when(When::Always)
        .listed(Listed::Keys),
    #[cfg(target_os = "macos")]
    row("Hide other apps", act!(HideOthers))
        .keys(&["cmd-alt-h"])
        .at(Bar::Rnote, 3, "Hide Others")
        .when(When::Always)
        .listed(Listed::Keys),
    #[cfg(target_os = "macos")]
    row("Show all apps", act!(ShowAll))
        .at(Bar::Rnote, 3, "Show All")
        .when(When::Always)
        .listed(Listed::Nowhere),
    row("Reload extensions", act!(ReloadExtensions)).script("reload-extensions"),
    row("Trust vault for network (Http)", act!(TrustVaultNetwork)),
    row("Revoke vault network trust", act!(UntrustVaultNetwork)),
    row("Always allow this vault's scripts", act!(AllowVaultCode)),
    row("Stop trusting this vault's scripts", act!(RevokeVaultCode)),
    // Help
    row("Help", act!(OpenHelp))
        .at(Bar::Help, 0, "rnote Help")
        .words("docs documentation")
        .when(When::Always)
        .script("open-help"),
    row("Keyboard shortcuts", act!(KeyboardShortcuts))
        .at(Bar::Help, 0, "Keyboard Shortcuts")
        .words("keys")
        .when(When::Always)
        .script("keyboard-shortcuts"),
    row("What's new", act!(WhatsNew))
        .at(Bar::Help, 0, "What's New")
        .words("releases changelog version")
        .when(When::Always)
        .script("whats-new"),
    row("Report a problem", act!(ReportProblem))
        .at(Bar::Help, 1, "Report a Problem...")
        .words("bug issue")
        .when(When::Always)
        .script("report-problem"),
    // The keyboard in the window
    row("Go to the sidebar", act!(FocusSidebar))
        .keys(&["secondary-alt-1"])
        .listed(Listed::Keys)
        .script("focus-sidebar"),
    row("Go to the note", act!(FocusEditor))
        .keys(&["secondary-alt-2"])
        .listed(Listed::Keys)
        .script("focus-note"),
    row("Go to the right panel", act!(FocusRightPanel))
        .keys(&["secondary-alt-3"])
        .listed(Listed::Keys)
        .script("focus-right-panel"),
    row("Go to the pane on the left", act!(FocusLeft))
        .keys(&["secondary-alt-left"])
        .elsewhere(&["alt-shift-left"])
        .listed(Listed::Keys)
        .script("focus-left"),
    row("Go to the pane on the right", act!(FocusRight))
        .keys(&["secondary-alt-right"])
        .elsewhere(&["alt-shift-right"])
        .listed(Listed::Keys)
        .script("focus-right"),
    row("Go to the pane above", act!(FocusUp))
        .keys(&["secondary-alt-up"])
        .elsewhere(&["alt-shift-up"])
        .listed(Listed::Keys)
        .script("focus-up"),
    row("Go to the pane below", act!(FocusDown))
        .keys(&["secondary-alt-down"])
        .elsewhere(&["alt-shift-down"])
        .listed(Listed::Keys)
        .script("focus-down"),
    row("First tab", act!(SelectTab(1)))
        .keys(&["secondary-1"])
        .listed(Listed::Keys)
        .script("first-tab"),
    tab("Tab 2", act!(SelectTab(2))).keys(&["secondary-2"]),
    tab("Tab 3", act!(SelectTab(3))).keys(&["secondary-3"]),
    tab("Tab 4", act!(SelectTab(4))).keys(&["secondary-4"]),
    tab("Tab 5", act!(SelectTab(5))).keys(&["secondary-5"]),
    tab("Tab 6", act!(SelectTab(6))).keys(&["secondary-6"]),
    tab("Tab 7", act!(SelectTab(7))).keys(&["secondary-7"]),
    tab("Tab 8", act!(SelectTab(8))).keys(&["secondary-8"]),
    row("Last tab", act!(SelectTab(9)))
        .keys(&["secondary-9"])
        .listed(Listed::Keys)
        .script("last-tab"),
    row("Quit", act!(Quit))
        .keys(&["secondary-q"])
        .at(Bar::Rnote, 4, "Quit rnote")
        .when(When::Always)
        .listed(Listed::Keys),
    // The Files tree
    tree("Row above", act!(TreeUp)).keys(&["up"]),
    tree("Row below", act!(TreeDown)).keys(&["down"]),
    tree("Close the folder", act!(TreeLeft)).keys(&["left"]),
    tree("Open the folder", act!(TreeRight)).keys(&["right"]),
    tree("Open the row", act!(TreeToggle)).keys(&["space"]),
    tree("Rename the row", act!(TreeRename)).keys(&["enter"]),
    tree("Move to Trash...", act!(TreeDelete))
        .keys(&["secondary-backspace"])
        .elsewhere(&["delete"]),
    tree("Undo the rename", act!(TreeUndo)).keys(&["secondary-z"]),
];

const fn heading(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    let row = edit(name, action).at(Bar::Format, 1, name);
    row.under("Heading").listed(Listed::Nowhere)
}

const fn block(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    let row = edit(name, action).at(Bar::Format, 2, name);
    row.under("Insert Block").listed(Listed::Nowhere)
}

const fn tab(name: &'static str, action: fn() -> Box<dyn Action>) -> Row {
    row(name, action).listed(Listed::Nowhere)
}

/// The commands Cmd+K lists.
pub fn in_finder() -> impl Iterator<Item = &'static Row> {
    COMMANDS.iter().filter(|row| row.listed == Listed::Finder)
}

/// What the commands with an action of type `action` need; one of them is enough.
pub fn needs(action: TypeId) -> &'static [When] {
    static NEEDS: LazyLock<HashMap<TypeId, Vec<When>>> = LazyLock::new(|| {
        let mut needs = HashMap::<_, Vec<_>>::new();
        for row in COMMANDS {
            let action = (row.action)().as_any().type_id();
            needs.entry(action).or_default().push(row.when);
        }
        needs
    });
    NEEDS.get(&action).map_or(&[], Vec::as_slice)
}

/// The action that `config.ts` calls `name`.
pub fn by_script_name(name: &str) -> Option<Box<dyn Action>> {
    let row = COMMANDS.iter().find(|row| row.script == Some(name))?;
    Some((row.action)())
}

/// What the command that `config.ts` calls `name` needs, or nothing for one of the scripts.
pub fn needs_of(name: &str) -> Option<When> {
    let row = COMMANDS.iter().find(|row| row.script == Some(name))?;
    Some(row.when)
}

pub fn is_command(action: &dyn Action) -> bool {
    COMMANDS.iter().any(|row| (row.action)().partial_eq(action))
}

/// The keys of every command.
pub fn bindings(cx: &App) -> Vec<KeyBinding> {
    let of = |row: &'static Row| {
        let keys = row.keys_on(cx).iter();
        keys.map(|key| bind(key, (row.action)(), row.context, cx))
    };
    COMMANDS.iter().flat_map(of).collect()
}

/// The key that the lists show for `action`, before `config.ts`.
pub fn first_key(action: &dyn Action, cx: &App) -> Option<KeyBinding> {
    let row = COMMANDS
        .iter()
        .find(|row| (row.action)().partial_eq(action))?;
    let key = row.keys_on(cx).first()?;
    Some(bind(key, (row.action)(), row.context, cx))
}

/// Binds `key`, which can have `secondary`, in `context`.
pub fn bind(
    key: &str,
    action: Box<dyn Action>,
    context: Option<&'static str>,
    cx: &App,
) -> KeyBinding {
    let key = &as_typed(key, cx);
    KeyBinding::load(key, action, context.map(self::context), false, None, cx).expect("a key")
}

pub fn context(name: &str) -> Rc<KeyBindingContextPredicate> {
    let context = KeyBindingContextPredicate::parse(name);
    context.expect("a context").into()
}

/// `key` of `config.ts` for this system: `cmd` is the main key, so one config fits each system.
pub fn main_key(key: &str) -> String {
    let stroke = |stroke: &str| {
        let part = |part: &str| match part.eq_ignore_ascii_case("cmd") {
            true => "secondary".to_string(),
            false => part.to_string(),
        };
        stroke.split('-').map(part).collect::<Vec<_>>().join("-")
    };
    key.split_whitespace()
        .map(stroke)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The symbols of a US keyboard, without Shift and with it.
const SYMBOLS: [&str; 2] = ["`1234567890-=[]\\;',./", "~!@#$%^&*()_+{}|:\"<>?"];

fn other_symbol(key: &str, from: usize) -> Option<char> {
    let at = SYMBOLS[from].find(key).filter(|_| key.len() == 1)?;
    SYMBOLS[1 - from][at..].chars().next()
}

/// `key` as the system sends it. Linux sends `ctrl-|` for `ctrl-shift-\`.
pub fn as_typed(key: &str, cx: &App) -> String {
    match cx.platform_info().os {
        OperatingSystem::Linux => with_symbols(key),
        _ => key.to_string(),
    }
}

/// The spellings of `key` that a binding needs. macOS sends `cmd-(` for `cmd-shift-9`, and the
/// menu bar shows the first one.
pub fn typed_forms(key: &str, cx: &App) -> Vec<String> {
    let mut all = vec![as_typed(key, cx), with_symbols(key)];
    all.dedup();
    all
}

/// The symbol that Shift and `key` give on a US keyboard.
pub fn shifted(key: &str) -> Option<char> {
    other_symbol(key, 0)
}

/// `key` with `(` for `shift-9`.
fn with_symbols(key: &str) -> String {
    let stroke = |stroke: &str| {
        let (mods, name) = parts(stroke);
        let mut mods: Vec<&str> = mods.split('-').filter(|part| !part.is_empty()).collect();
        let is_shift = |part: &&str| part.eq_ignore_ascii_case("shift");
        let symbol = other_symbol(name, 0).filter(|_| mods.iter().any(is_shift));
        let Some(symbol) = symbol.map(String::from) else {
            return stroke.to_string();
        };
        mods.retain(|part| !is_shift(part));
        mods.push(&symbol);
        mods.join("-")
    };
    let strokes = key.split_whitespace().map(stroke);
    strokes.collect::<Vec<_>>().join(" ")
}

/// `stroke` as `config.ts` writes it, so that one config fits each system.
pub fn key_of(stroke: &Keystroke, cx: &App) -> String {
    let mods = stroke.modifiers;
    // Plus has a key of its own on a number pad.
    let symbol = other_symbol(&stroke.key, 1).filter(|_| stroke.key != "+" && has_us_keys(cx));
    let is_mac = cx.platform_info().is_mac();
    let names = [
        (if is_mac { "cmd" } else { "super" }, mods.platform),
        (if is_mac { "ctrl" } else { "cmd" }, mods.control),
        ("alt", mods.alt),
        ("shift", mods.shift || symbol.is_some()),
    ];
    let mut key: String = names
        .into_iter()
        .filter(|(_, is_down)| *is_down)
        .map(|(name, _)| format!("{name}-"))
        .collect();
    match symbol {
        Some(symbol) => key.push(symbol),
        None => key.push_str(&stroke.key),
    }
    key
}

/// The symbols are on the same keys as on a US keyboard.
fn has_us_keys(cx: &App) -> bool {
    let layout = cx.keyboard_layout();
    let is_us = |name: &str| {
        let name = name.to_ascii_lowercase();
        name == "us" || name.ends_with(".us") || name.ends_with(".abc") || name.contains("(us)")
    };
    is_us(layout.id()) || is_us(layout.name())
}

/// The modifiers of one stroke and its key.
fn parts(stroke: &str) -> (&str, &str) {
    match stroke.strip_suffix("--") {
        Some(mods) => (mods, "-"),
        None => stroke.rsplit_once('-').unwrap_or(("", stroke)),
    }
}

/// The words for `key`, such as `Cmd+Option+T` or `Ctrl+Alt+T` for `secondary-alt-t`.
pub fn spell(key: &str, cx: &App) -> String {
    let is_mac = cx.platform_info().is_mac();
    // GPUI reads a capital letter as Shift and the letter.
    let is_capital = key.ends_with(|c: char| c.is_ascii_uppercase());
    let key = match key.rsplit_once('-') {
        Some((mods, letter)) if is_capital && letter.len() == 1 => {
            &format!("{mods}-shift-{letter}")
        }
        _ => key,
    };
    let key = &key.to_ascii_lowercase();
    let (mods, name) = parts(key);
    let mut mods: Vec<&str> = mods.split('-').filter(|part| !part.is_empty()).collect();
    mods.sort_by_key(|part| match *part {
        "ctrl" => 0,
        "alt" => 2,
        "shift" => 3,
        _ => 1,
    });
    let mods = mods.into_iter().map(|part| match part {
        "secondary" | "cmd" if is_mac => "Cmd".into(),
        "secondary" | "cmd" | "ctrl" => "Ctrl".into(),
        "alt" if is_mac => "Option".into(),
        "super" | "win" if is_mac => "Cmd".into(),
        "super" | "win" => "Super".into(),
        other => capitalized(other),
    });
    let name = match name {
        "enter" if is_mac => "Return".into(),
        other => capitalized(other),
    };
    let mut words: Vec<String> = mods.collect();
    words.dedup();
    words.push(name);
    words.join("+")
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

#[cfg(test)]
mod tests;
