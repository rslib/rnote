//! Every action, and the keys that are on now.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, KeybindingKeystroke, Modifiers,
};
use rnote_client::script::{CommandKeys, is_command_name, is_key};

use crate::commands::{self, COMMANDS};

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
    set: Vec<CommandKeys>,
}

impl Global for BaseKeys {}

/// Replaces the extension keymap with the `set` of the vault `owner`.
pub fn apply_ext_keymap(cx: &mut App, owner: PathBuf, set: &[CommandKeys]) {
    if !cx.has_global::<BaseKeys>() {
        let base = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(BaseKeys {
            base,
            owner: None,
            set: Vec::new(),
        });
    }
    cx.global_mut::<BaseKeys>().owner = Some(owner);
    rebind(cx, set);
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

fn rebind(cx: &mut App, set: &[CommandKeys]) {
    let keys = cx.global_mut::<BaseKeys>();
    let mut base = keys.base.clone();
    let changed = keys.set != set;
    keys.set = set.to_vec();
    let ext = bindings_of(set, cx);
    let named: Vec<_> = in_use(set).map(|c| named(&c.command)).collect();
    base.retain(|key| {
        let is_named = named
            .iter()
            .any(|action| key.action().partial_eq(&**action));
        !is_named && (!commands::is_command(key.action()) || !ext.iter().any(|e| hides(e, key)))
    });
    cx.clear_key_bindings();
    // The menu shows the first key of an action, and the last binding of a key runs.
    cx.bind_keys(ext.clone());
    cx.bind_keys(base);
    cx.bind_keys(ext);
    if changed {
        crate::menus::keys_changed(cx);
    }
}

/// The entries that count. One with only bad keys leaves the command as it is.
pub fn in_use(set: &[CommandKeys]) -> impl Iterator<Item = &CommandKeys> {
    set.iter()
        .filter(|c| is_command_name(&c.command))
        .filter(|c| c.keys.is_empty() || c.keys.iter().any(|key| is_key(key)))
}

/// The bindings of `set` with no key that a later one takes.
fn bindings_of(set: &[CommandKeys], cx: &App) -> Vec<KeyBinding> {
    let mut out: Vec<KeyBinding> = Vec::new();
    for entry in in_use(set).collect::<Vec<_>>().into_iter().rev() {
        let is_free = |key: &KeyBinding| !out.iter().any(|later| hides(later, key));
        let of: Vec<_> = entry_bindings(entry, cx)
            .into_iter()
            .filter(is_free)
            .collect();
        out.splice(0..0, of);
    }
    out
}

/// True when `set` takes the key of the command binding `base`.
pub fn hides(set: &KeyBinding, base: &KeyBinding) -> bool {
    let context = |key: &KeyBinding| key.predicate().map(|p| p.to_string());
    let everywhere = context(set).is_none() && context(base).as_deref() != Some(commands::TREE);
    let is_there = everywhere || context(set) == context(base);
    is_there && strokes(set).eq(strokes(base))
}

/// The strokes of `key`, with one spelling for `shift-9` and `(`.
fn strokes(key: &KeyBinding) -> impl Iterator<Item = (Modifiers, String)> {
    let stroke = |stroke: &KeybindingKeystroke| {
        let mut mods = *stroke.modifiers();
        let symbol = commands::shifted(stroke.key()).filter(|_| mods.shift);
        mods.shift &= symbol.is_none();
        (mods, symbol.map_or(stroke.key().into(), String::from))
    };
    key.keystrokes().iter().map(stroke)
}

/// The bindings from before the keys of the scripts.
pub fn base_keys(cx: &App) -> Vec<KeyBinding> {
    match cx.try_global::<BaseKeys>() {
        Some(keys) => keys.base.clone(),
        None => cx.key_bindings().borrow().bindings().cloned().collect(),
    }
}

type Context = Option<Rc<KeyBindingContextPredicate>>;

/// Where a command of rnote has its keys. Text fields have those of the Edit menu too.
fn contexts(action: &dyn Action, cx: &App) -> Vec<Context> {
    let mut out: Vec<Context> = Vec::new();
    let base = cx.try_global::<BaseKeys>().map(|keys| &keys.base[..]);
    for key in base.unwrap_or_default() {
        let context = key.predicate();
        if key.action().partial_eq(action) && !out.contains(&context) {
            out.push(context);
        }
    }
    let own = COMMANDS
        .iter()
        .find(|row| (row.action)().partial_eq(action));
    let own = own.and_then(|row| row.context).map(commands::context);
    if out.is_empty() {
        out.push(own);
    }
    out
}

fn entry_bindings(entry: &CommandKeys, cx: &App) -> Vec<KeyBinding> {
    let of = |key: &String| key_bindings(&entry.command, key, cx);
    entry.keys.iter().flat_map(of).collect()
}

/// `key` for `command`, once for each place where the command has its keys.
pub fn key_bindings(command: &str, key: &str, cx: &App) -> Vec<KeyBinding> {
    if !is_key(key) {
        return Vec::new();
    }
    let action = named(command);
    let contexts = contexts(&*action, cx);
    let mut out = Vec::new();
    for key in commands::typed_forms(&commands::main_key(key), cx) {
        let bind = |context: &Context| {
            let action = action.boxed_clone();
            KeyBinding::load(&key, action, context.clone(), false, None, cx).ok()
        };
        out.extend(contexts.iter().filter_map(bind));
    }
    out
}

/// The action of a command by its name in the scripts: one of rnote, else one of theirs.
pub fn named(command: &str) -> Box<dyn Action> {
    commands::by_script_name(command).unwrap_or_else(|| {
        let name = command.strip_prefix("ext:").unwrap_or(command);
        Box::new(RunExtCommand(name.to_string()))
    })
}

/// The first key of `action` in words when `config.ts` changes it: empty when it has none now.
pub fn changed_key(action: &dyn Action, set: &[CommandKeys], cx: &App) -> Option<String> {
    let on = bindings_of(set, cx);
    let Some(entry) = in_use(set).find(|entry| named(&entry.command).partial_eq(action)) else {
        let key = commands::first_key(action, cx)?;
        return on.iter().any(|b| hides(b, &key)).then(String::new);
    };
    let is_on = |key: &&String| {
        let runs = |b: &KeyBinding| {
            let of_action = on.iter().filter(|b| b.action().partial_eq(action));
            of_action
                .into_iter()
                .any(|on| on.keystrokes() == b.keystrokes())
        };
        key_bindings(&entry.command, key, cx).iter().any(runs)
    };
    let key = entry.keys.iter().find(is_on);
    Some(key.map_or(String::new(), |key| commands::spell(key, cx)))
}
