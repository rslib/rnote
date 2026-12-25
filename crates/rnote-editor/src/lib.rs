//! The text model of the editor: a buffer, selections, motions, undo and a block merge.

mod buffer;
mod editor;
mod merge;
pub mod motion;
mod plain;
mod remote;
mod selection;

pub use buffer::{Buffer, EditError};
pub use editor::{Edit, Editor, GROUP_PAUSE, Transaction};
pub use merge::{Conflict, Merged, Pick, merge3, resolve};
pub use plain::word_edit;
pub use remote::{Replace, changed_range};
pub use ropey::Rope;
pub use selection::{Selection, Selections};
