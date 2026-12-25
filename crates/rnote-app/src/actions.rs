//! Every action, its key and the menus.

use std::path::{Path, PathBuf};

use gpui_kit::{Action, App, Global, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem};
use rnote_client::script::KeyBindingSpec;

use crate::state::AppState;

gpui_kit::actions!(
    rnote,
    [
        Quit,
        NewNote,
        NewSecretNote,
        NotePassword,
        MakeSecret,
        ChangeMainPassword,
        LockSecretNotes,
        NewBoard,
        ImportBoard,
        OpenVault,
        CloseTab,
        SplitRight,
        SplitDown,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        TreeUp,
        TreeDown,
        TreeLeft,
        TreeRight,
        TreeToggle,
        TreeRename,
        TreeDelete,
        TreeUndo,
        OpenFinder,
        OpenTasks,
        OpenGraph,
        OpenHistory,
        ApplyHeldEdit,
        ToggleSidebar,
        ToggleVaultRail,
        ToggleSourceMode,
        OpenDailyNote,
        InsertTemplate,
        RefreshPaperNotes,
        CopyPaperPdf,
        OpenVaultConfig,
        MoveTabToWindow,
        GoBack,
        GoForward,
        OpenSearch,
        ToggleRightPanel,
        ToggleBottomPanel,
        FocusSidebar,
        FocusEditor,
        FocusRightPanel,
        ReloadExtensions,
        TrustVaultNetwork,
        UntrustVaultNetwork,
        AllowVaultCode,
        RevokeVaultCode,
    ]
);

/// Opens the n-th recent vault (from 0).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct OpenRecent(pub usize);

/// Picks the n-th tab (1 to 9; 9 is the last).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct SelectTab(pub usize);

/// Runs the `command` of this name.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct RunExtCommand(pub String);

/// Opens the `pane` of this id.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct OpenExtPane(pub String);

/// The key context of the Files tree.
pub const TREE: &str = "Tree";

pub fn bind_keys(cx: &mut App) {
    let mut keys = vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-k", OpenFinder, None),
        KeyBinding::new("cmd-shift-t", OpenTasks, None),
        KeyBinding::new("cmd-alt-g", OpenGraph, None),
        KeyBinding::new("cmd-shift-s", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-e", ToggleSourceMode, None),
        KeyBinding::new("cmd-alt-t", OpenDailyNote, None),
        KeyBinding::new("cmd-alt-j", ApplyHeldEdit, None),
        KeyBinding::new("cmd-shift-f", OpenSearch, None),
        KeyBinding::new("cmd-alt-\\", ToggleRightPanel, None),
        KeyBinding::new("cmd-alt-1", FocusSidebar, None),
        KeyBinding::new("cmd-alt-2", FocusEditor, None),
        KeyBinding::new("cmd-alt-3", FocusRightPanel, None),
        KeyBinding::new("cmd-,", OpenVaultConfig, None),
        KeyBinding::new("cmd-n", NewNote, None),
        KeyBinding::new("cmd-o", OpenVault, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-\\", SplitRight, None),
        KeyBinding::new("cmd-shift-\\", SplitDown, None),
        KeyBinding::new("cmd-alt-left", FocusLeft, None),
        KeyBinding::new("cmd-alt-right", FocusRight, None),
        KeyBinding::new("cmd-alt-up", FocusUp, None),
        KeyBinding::new("cmd-alt-down", FocusDown, None),
        KeyBinding::new("up", TreeUp, Some(TREE)),
        KeyBinding::new("down", TreeDown, Some(TREE)),
        KeyBinding::new("left", TreeLeft, Some(TREE)),
        KeyBinding::new("right", TreeRight, Some(TREE)),
        KeyBinding::new("space", TreeToggle, Some(TREE)),
        KeyBinding::new("enter", TreeRename, Some(TREE)),
        KeyBinding::new("cmd-backspace", TreeDelete, Some(TREE)),
        KeyBinding::new("cmd-z", TreeUndo, Some(TREE)),
    ];
    keys.extend(
        [
            ("cmd-1", 1),
            ("cmd-2", 2),
            ("cmd-3", 3),
            ("cmd-4", 4),
            ("cmd-5", 5),
            ("cmd-6", 6),
            ("cmd-7", 7),
            ("cmd-8", 8),
            ("cmd-9", 9),
        ]
        .map(|(k, n)| KeyBinding::new(k, SelectTab(n), None)),
    );
    cx.bind_keys(keys);
    crate::editor::bind_keys(cx);
    crate::finder::bind_keys(cx);
}

struct BaseKeys {
    /// The bindings from before the first extension keymap, the component library's included.
    base: Vec<KeyBinding>,
    /// The vault whose keymap is on.
    owner: Option<PathBuf>,
}

impl Global for BaseKeys {}

/// Replaces the extension keymap with the `bindings` of the vault `owner`.
pub fn apply_ext_keymap(cx: &mut App, owner: PathBuf, bindings: &[KeyBindingSpec]) {
    if !cx.has_global::<BaseKeys>() {
        let base = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(BaseKeys { base, owner: None });
    }
    cx.global_mut::<BaseKeys>().owner = Some(owner);
    rebind(cx, bindings);
}

/// Restores the default keys when the keymap on is the one of the vault `owner`.
pub fn clear_ext_keymap_for(cx: &mut App, owner: &Path) {
    let owns = cx
        .try_global::<BaseKeys>()
        .is_some_and(|k| k.owner.as_deref() == Some(owner));
    if owns {
        cx.global_mut::<BaseKeys>().owner = None;
        rebind(cx, &[]);
    }
}

fn rebind(cx: &mut App, bindings: &[KeyBindingSpec]) {
    let base = cx.global::<BaseKeys>().base.clone();
    cx.clear_key_bindings();
    cx.bind_keys(base);
    let ext: Vec<KeyBinding> = bindings.iter().filter_map(|b| ext_binding(b, cx)).collect();
    cx.bind_keys(ext);
}

/// `None` for a binding with no key, no command or one that does not parse.
fn ext_binding(spec: &KeyBindingSpec, cx: &App) -> Option<KeyBinding> {
    let key = spec.key.trim();
    let command = spec.command.trim();
    if key.is_empty() || command.is_empty() {
        return None;
    }
    let when = match &spec.when {
        Some(w) => Some(KeyBindingContextPredicate::parse(w).ok()?.into()),
        None => None,
    };
    let action: Box<dyn Action> = match command {
        "open-finder" => Box::new(OpenFinder),
        "toggle-sidebar" => Box::new(ToggleSidebar),
        "close-tab" => Box::new(CloseTab),
        "open-daily-note" => Box::new(OpenDailyNote),
        "split-right" => Box::new(SplitRight),
        "split-down" => Box::new(SplitDown),
        "toggle-source-mode" => Box::new(ToggleSourceMode),
        "new-note" => Box::new(NewNote),
        "open-search" => Box::new(OpenSearch),
        "toggle-right-panel" => Box::new(ToggleRightPanel),
        "toggle-bottom-panel" => Box::new(ToggleBottomPanel),
        "reload-extensions" => Box::new(ReloadExtensions),
        "open-tasks" => Box::new(OpenTasks),
        "open-graph" => Box::new(OpenGraph),
        "go-back" => Box::new(GoBack),
        "go-forward" => Box::new(GoForward),
        other => Box::new(RunExtCommand(
            other.strip_prefix("ext:").unwrap_or(other).to_string(),
        )),
    };
    KeyBinding::load(key, action, when, false, None, cx).ok()
}

/// Sets the menu bar. Call it again when the recent list changes.
pub fn set_menus(state: &AppState, secrets: bool, cx: &mut App) {
    let recent = state.recent.iter().enumerate().map(|(i, p)| {
        let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or(p);
        MenuItem::action(name.to_string(), OpenRecent(i))
    });
    cx.set_menus([
        Menu::new("rnote").items([
            MenuItem::action("Open Config", OpenVaultConfig),
            MenuItem::separator(),
            MenuItem::action("Quit rnote", Quit),
        ]),
        Menu::new("File").items(
            std::iter::once(MenuItem::action("New Note", NewNote))
                .chain(secrets.then(|| MenuItem::action("New secret note", NewSecretNote)))
                .chain([
                    MenuItem::action("Lock secret notes", LockSecretNotes),
                    MenuItem::action("New Board", NewBoard),
                    MenuItem::action("Import Canvas or Excalidraw", ImportBoard),
                    MenuItem::action("Open Daily Note", OpenDailyNote),
                    MenuItem::action("Insert Template", InsertTemplate),
                    MenuItem::action("Open Vault...", OpenVault),
                    MenuItem::submenu(Menu::new("Open Recent").items(recent)),
                    MenuItem::separator(),
                    MenuItem::action("Close Tab", CloseTab),
                ]),
        ),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Right Panel", ToggleRightPanel),
            MenuItem::action("Search in Vault", OpenSearch),
            MenuItem::action("Open Graph View", OpenGraph),
            MenuItem::action("Toggle Source Mode", ToggleSourceMode),
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
            MenuItem::separator(),
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
        ]),
    ]);
}
