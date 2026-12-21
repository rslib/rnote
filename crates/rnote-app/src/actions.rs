//! Every action, its key and the menus.

use gpui_kit::{Action, App, KeyBinding, Menu, MenuItem};

use crate::state::AppState;

gpui_kit::actions!(
    rnote,
    [
        Quit,
        OpenThemeFile,
        NewNote,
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
        ToggleSourceMode,
        OpenDailyNote,
        InsertTemplate,
        OpenVaultConfig,
        MoveTabToWindow,
        GoBack,
        GoForward,
        OpenSearch,
        ToggleRightPanel,
        FocusSidebar,
        FocusEditor,
        FocusRightPanel,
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
        KeyBinding::new("cmd-,", OpenThemeFile, None),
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

/// Sets the menu bar. Call it again when the recent list changes.
pub fn set_menus(state: &AppState, cx: &mut App) {
    let recent = state.recent.iter().enumerate().map(|(i, p)| {
        let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or(p);
        MenuItem::action(name.to_string(), OpenRecent(i))
    });
    cx.set_menus([
        Menu::new("rnote").items([
            MenuItem::action("Open Theme File", OpenThemeFile),
            MenuItem::action("Open Vault Config", OpenVaultConfig),
            MenuItem::separator(),
            MenuItem::action("Quit rnote", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Note", NewNote),
            MenuItem::action("New Board", NewBoard),
            MenuItem::action("Import Canvas or Excalidraw", ImportBoard),
            MenuItem::action("Open Daily Note", OpenDailyNote),
            MenuItem::action("Insert Template", InsertTemplate),
            MenuItem::action("Open Vault...", OpenVault),
            MenuItem::submenu(Menu::new("Open Recent").items(recent)),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
        ]),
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
