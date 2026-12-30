//! Every action, and the keys that are on now.

use std::path::{Path, PathBuf};

use std::collections::HashMap;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, SharedString,
};
use rnote_client::script::KeyBindingSpec;

use crate::commands::{self, COMMANDS, Listed};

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
        CloseVault,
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
        OpenPages,
        ApplyHeldEdit,
        ToggleSidebar,
        ToggleVaultRail,
        ToggleSourceMode,
        OpenDailyNote,
        InsertTemplate,
        RefreshPaperNotes,
        CopyPaperPdf,
        OpenVaultConfig,
        ToggleSettings,
        CheckUpdates,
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
        NewWindow,
        CloseWindow,
        RenameFile,
        MoveFile,
        ShowInFinder,
        TrashFile,
        BiggerText,
        SmallerText,
        ActualSize,
        ToggleSkin,
        ToggleFullScreen,
        MinimizeWindow,
        ZoomWindow,
        NextTab,
        PreviousTab,
        OpenHelp,
        KeyboardShortcuts,
        WhatsNew,
        ReportProblem,
    ]
);

#[cfg(target_os = "macos")]
gpui_kit::actions!(rnote, [About, Hide, HideOthers, ShowAll, BringAllToFront]);

/// Opens the n-th recent vault (from 0).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct OpenRecent(pub usize);

/// Makes a note from the template file at this vault path.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = rnote, no_json)]
pub struct NewFromTemplate(pub String);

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

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(commands::bindings(cx));
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new(
        "ctrl-shift-z",
        gpui_kit::component::input::Redo,
        Some("Input"),
    )]);
    crate::editor::bind_keys(cx);
    crate::finder::bind_keys(cx);
}

struct BaseKeys {
    /// The bindings from before the first extension keymap, the component library's included.
    base: Vec<KeyBinding>,
    /// The vault whose keymap is on.
    owner: Option<PathBuf>,
    /// The extension keymap that is on.
    set: Vec<KeyBindingSpec>,
}

impl Global for BaseKeys {}

/// Replaces the extension keymap with the `bindings` of the vault `owner`.
pub fn apply_ext_keymap(cx: &mut App, owner: PathBuf, bindings: &[KeyBindingSpec]) {
    if !cx.has_global::<BaseKeys>() {
        let base = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(BaseKeys {
            base,
            owner: None,
            set: Vec::new(),
        });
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
    let keys = cx.global_mut::<BaseKeys>();
    let mut base = keys.base.clone();
    let changed = keys.set != bindings;
    keys.set = bindings.to_vec();
    let ext: Vec<KeyBinding> = bindings.iter().filter_map(|b| ext_binding(b, cx)).collect();
    base.retain(|key| !commands::is_command(key.action()) || !ext.iter().any(|e| hides(e, key)));
    cx.clear_key_bindings();
    // The menu shows the first key of an action, and the last binding of a key runs.
    cx.bind_keys(ext.clone());
    cx.bind_keys(base);
    cx.bind_keys(ext);
    if changed {
        crate::menus::keys_changed(cx);
    }
}

/// True when `set` takes the key of the command binding `base`.
fn hides(set: &KeyBinding, base: &KeyBinding) -> bool {
    let context = |key: &KeyBinding| key.predicate().map(|p| p.to_string());
    let everywhere = context(set).is_none() && context(base).as_deref() != Some(commands::TREE);
    set.keystrokes() == base.keystrokes() && (everywhere || context(set) == context(base))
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
    KeyBinding::load(
        &commands::as_typed(&commands::main_key(key), cx),
        named(command),
        when,
        false,
        None,
        cx,
    )
    .ok()
}

/// The action of a command by its name in the scripts: one of rnote, else one of theirs.
pub fn named(command: &str) -> Box<dyn Action> {
    commands::by_script_name(command).unwrap_or_else(|| {
        let name = command.strip_prefix("ext:").unwrap_or(command);
        Box::new(RunExtCommand(name.to_string()))
    })
}

/// One command and the keys that run it now.
pub struct KeyLine {
    pub name: SharedString,
    pub keys: Vec<SharedString>,
    /// `config.ts` gave it a key.
    pub changed: bool,
}

/// The commands of the app and of the scripts: the common ones first, the ones with no key last.
pub fn key_list(commands: &[String], set: &[KeyBindingSpec], cx: &App) -> Vec<KeyLine> {
    let listed = COMMANDS.iter().filter(|row| row.listed != Listed::Nowhere);
    let listed = listed.map(|row| (row.name.into(), (row.action)()));
    let scripts = commands.iter().map(|name| {
        let action: Box<dyn Action> = Box::new(RunExtCommand(name.clone()));
        (name.clone().into(), action)
    });
    let all = listed.chain(scripts);

    // A symbol that the user wrote stays: its key is not the one of a US keyboard.
    let is_symbol = |b: &&KeyBindingSpec| {
        let key = commands::main_key(&b.key);
        commands::as_typed(&key, cx) == key
    };
    let symbols = set.iter().filter(is_symbol);
    let symbols: Vec<KeyBinding> = symbols.filter_map(|b| ext_binding(b, cx)).collect();
    let stroke_text = |key: &KeyBinding| {
        let is_symbol = symbols.iter().any(|b| b.keystrokes() == key.keystrokes());
        stroke_text(key, is_symbol, cx)
    };
    let set: Vec<KeyBinding> = set.iter().filter_map(|b| ext_binding(b, cx)).collect();
    let map = cx.key_bindings();
    let map = map.borrow();
    let mut live = HashMap::new();
    for (i, binding) in map.bindings().enumerate() {
        live.insert(
            (
                stroke_text(binding),
                binding.predicate().map(|p| p.to_string()),
            ),
            i,
        );
    }
    let mut lines: Vec<KeyLine> = all
        .map(|(name, action)| {
            let runs = |b: &KeyBinding| b.action().partial_eq(&*action);
            let keys = map.bindings().enumerate().filter(|(i, b)| {
                let key = (stroke_text(b), b.predicate().map(|p| p.to_string()));
                runs(b) && live.get(&key) == Some(i)
            });
            let mut keys: Vec<SharedString> = keys.map(|(_, b)| stroke_text(b).into()).collect();
            // Text fields bind the keys of the Edit menu again.
            keys.dedup();
            KeyLine {
                name,
                keys,
                changed: set.iter().any(runs),
            }
        })
        .collect();
    lines.sort_by_key(|line| line.keys.is_empty());
    lines
}

fn stroke_text(binding: &KeyBinding, is_symbol: bool, cx: &App) -> String {
    let strokes = binding.keystrokes().iter().map(|key| {
        let mut modifiers = *key.modifiers();
        let symbol = commands::with_shift(key.key(), cx).filter(|_| !is_symbol);
        modifiers.shift |= symbol.is_some();
        Kbd::format(&Keystroke {
            modifiers,
            key: symbol.unwrap_or_else(|| key.key().into()),
            key_char: None,
        })
    });
    strokes.collect::<Vec<_>>().join(" ")
}

/// True when `config.ts` gives the first key of `action` to a command that runs everywhere.
pub fn takes_key(action: &dyn Action, set: &[KeyBindingSpec], cx: &App) -> bool {
    let Some(key) = commands::first_key(action, cx) else {
        return false;
    };
    let set = set.iter().filter(|b| b.when.is_none());
    set.filter_map(|b| ext_binding(b, cx))
        .any(|b| b.keystrokes() == key.keystrokes())
}

/// The key that `config.ts` gives `action`, in words.
pub fn set_key(action: &dyn Action, set: &[KeyBindingSpec], cx: &App) -> Option<String> {
    let runs =
        |b: &&KeyBindingSpec| ext_binding(b, cx).is_some_and(|b| b.action().partial_eq(action));
    set.iter()
        .rev()
        .find(runs)
        .map(|b| commands::spell(&b.key, cx))
}
