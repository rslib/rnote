//! The lines between a window of the app and the script program: one JSON value per line each way.
//! A connection is one window, and its end stops what the window runs.

use rnote_core::Hash;
use rnote_core::plot::{Drawing, Plot, Slot};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::trust::{CommandKind, command_key};

use super::theme::SkinSource;
use super::types::{
    ExtError, ExtManifest, ExtUiCommand, PointerEvent, Proposal, ProposedFile, Saved, SurfaceKind,
};

/// From the window to the scripts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToScript {
    /// Gets a [`FromScript::Answer`] with the same `id`.
    Call { id: u64, call: Call },
    /// The owner changed a setting. Gets a [`FromScript::Answer`] with the same `id` and a
    /// [`ConfigAnswer`]. Only the app sends it.
    ChangeConfig { id: u64, change: ConfigChange },
    /// The note and the panes that the window shows now.
    Window { note: Option<String>, state: Value },
    /// The answers of the user about this vault changed. With `revoked` its scripts may no
    /// longer run, which the other connections get as [`FromScript::Revoked`].
    Trust { revoked: bool },
    /// Loads the scripts again, their imports included. With `fresh` the commands of the load
    /// run again too, which only the user may ask for.
    Reload { fresh: bool },
    /// The app wrote the user's own config. Loads only what changed. Only the app sends it.
    ConfigWritten,
    /// The user allowed the command with this [`CommandAsk::key`]. Only the app sends it.
    CommandAllowed(Hash),
    /// All commands of this vault that the user refused since the app started. They ask no more
    /// while this window is connected. Only the app sends it.
    CommandsRefused(Vec<Hash>),
    /// `run` goes up when the window starts its canvas blocks anew. An act of a new `run` stops
    /// the blocks of the old one.
    Canvas { run: u64, act: CanvasAct },
}

/// Which `config.ts` a change is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigScope {
    /// The one in `.rnote`.
    Vault,
    /// The user's own one, for all vaults.
    Global,
}

impl std::fmt::Debug for ConfigChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigChange")
            .field("scope", &self.scope)
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigChange {
    pub scope: ConfigScope,
    /// The hash of the bytes that the change starts from. `None` when there was no file.
    pub base: Option<Hash>,
    /// The text started from no file, so the owner wrote all of it here.
    pub is_new: bool,
    /// The whole new text.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigAnswer {
    /// The file has the new text, with this hash. A state comes when it is loaded.
    Written { hash: Hash },
    /// The file is as it was. `why` is a sentence for the user.
    Refused { why: String },
}

/// Asks the skins of a window to draw one part, such as `file`, for each of `items`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkinAsk {
    pub sources: Vec<SkinSource>,
    pub part: String,
    pub items: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Call {
    Block {
        name: String,
        source: String,
        note: String,
    },
    Command {
        name: String,
        note: String,
    },
    Slash {
        name: String,
        note: String,
    },
    Variable {
        name: String,
        ctx: Value,
    },
    Hook {
        event: String,
        payload: Value,
    },
    Theme {
        mode: String,
        palette: Value,
    },
    Daily {
        input: Value,
    },
    Attachments {
        note: String,
    },
    Render {
        kind: SurfaceKind,
        id: String,
        ctx: Value,
    },
    Action {
        kind: SurfaceKind,
        id: String,
        action: String,
        payload: Value,
    },
    Key {
        id: String,
        key: String,
    },
    Pointer {
        id: String,
        event: PointerEvent,
    },
    Tick {
        id: String,
        ms: f64,
    },
    /// Gets a tree for each item, in a list.
    Skin(SkinAsk),
    Judge(Proposal),
    /// What the checks say about the note as it is.
    Problems(ProposedFile),
    /// The text of the note with its stamps, or none when they change nothing.
    Stamp(Saved),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CanvasAct {
    /// Runs `source` as the block `block`, in place of what the block ran before.
    Run {
        block: u64,
        source: String,
    },
    Stop(u64),
    /// A block out of view draws nothing, and its timers wait.
    Show(u64, bool),
    Click(u64, PlotSpot),
    Tip(u64, PlotSpot),
    /// Gets a [`FromScript::Drawing`] with the same `id`.
    Draw {
        id: u64,
        ask: DrawAsk,
    },
    /// Runs the blocks again that read one of these notes.
    Changed(Vec<String>),
    /// Stops all blocks.
    End,
}

/// From the scripts to the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FromScript {
    Answer {
        id: u64,
        result: Result<Value, ExtError>,
    },
    State(Box<ScriptState>),
    /// Another window took back what the user allowed. A state comes next.
    Revoked,
    Ui(ExtUiCommand),
    Canvas {
        run: u64,
        event: CanvasEvent,
    },
    /// `None` when the draw is too old or the script failed, which an event tells.
    Drawing {
        id: u64,
        drawing: Option<Drawing>,
    },
}

/// What is loaded. The first one comes when the first load ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptState {
    /// Goes up with each load that worked, so the same number means the same scripts.
    pub load: u64,
    /// The scripts that gave `manifest`. They run a moment before their state comes.
    pub scripts: Option<u64>,
    /// Goes up when a picture of a skin changed.
    pub pictures: u64,
    pub manifest: ExtManifest,
    /// The version of the vault's scripts that waits for the answer of the user.
    pub waiting: Option<Hash>,
    /// The version of the vault's scripts that may run, `lib` included.
    pub code: Option<Hash>,
    /// What went wrong in the last load.
    pub notice: Option<String>,
    /// The last load failed, so `manifest` is not what the files say.
    pub failed: bool,
    /// The texts that the last load read.
    pub configs: ConfigHashes,
    /// The command that waits for the answer of the user, the oldest one when there are more.
    pub command: Option<CommandAsk>,
}

/// A command that a script of the vault wants to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAsk {
    /// The full path.
    pub program: String,
    pub args: Vec<String>,
    /// The full path of the folder that it runs in.
    pub folder: String,
    /// The user started it, so it does not start again by itself after a yes.
    pub by_user: bool,
}

impl CommandAsk {
    /// What an answer is about, made from the parts that the user saw.
    pub fn key(&self) -> Hash {
        self.key_of(CommandKind::Script)
    }

    /// The same for a command that gives the main password.
    pub fn password_key(&self) -> Hash {
        self.key_of(CommandKind::Password)
    }

    fn key_of(&self, kind: CommandKind) -> Hash {
        command_key(kind, &self.folder, &self.program, &self.args)
    }
}

/// The hash of each `config.ts`, or `None` where there is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigHashes {
    pub vault: Option<Hash>,
    pub global: Option<Hash>,
}

/// What a canvas block did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CanvasEvent {
    /// `seq` names this draw in a later [`CanvasAct::Click`].
    Plot {
        block: u64,
        seq: u32,
        plot: Plot,
    },
    /// The script ended and drew nothing.
    Quiet {
        block: u64,
    },
    Error {
        block: u64,
        message: String,
    },
    /// The script runs again, since a note that it read changed or another script used all the
    /// time or memory. Until `starts`, its plots are of the old run.
    Again {
        block: u64,
        starts: bool,
    },
    /// The answer to [`CanvasAct::Tip`].
    Tip {
        block: u64,
        spot: PlotSpot,
        text: Option<String>,
    },
}

/// A row of a mark in one draw of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlotSpot {
    pub seq: u32,
    pub mark: u32,
    pub row: u32,
}

/// The slots of a scene that wait for the script. `frame` is the part of the plot with the
/// marks, as x, y, width and height.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawAsk {
    pub block: u64,
    pub seq: u32,
    pub slots: Vec<Slot>,
    pub frame: [f32; 4],
}
