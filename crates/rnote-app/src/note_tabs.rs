//! The tabs that show something of a note and not the note itself.

use crate::sidebar::tree;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteTab {
    History,
    Pages,
}

impl NoteTab {
    pub const ALL: [NoteTab; 2] = [NoteTab::History, NoteTab::Pages];

    fn prefix(self) -> &'static str {
        match self {
            NoteTab::History => "@history/",
            NoteTab::Pages => "@pages/",
        }
    }

    /// The path of this tab for the note at `note`.
    pub fn path(self, note: &str) -> String {
        format!("{}{note}", self.prefix())
    }

    /// The note of the tab at `path` when it is one of these.
    pub fn note(self, path: &str) -> Option<&str> {
        path.strip_prefix(self.prefix()).filter(|p| !p.is_empty())
    }
}

/// The note that the tab at `path` is about; the path itself for any other tab.
pub fn note_of(path: &str) -> &str {
    let mut tabs = NoteTab::ALL.iter();
    tabs.find_map(|tab| tab.note(path)).unwrap_or(path)
}

pub fn is_note_tab(path: &str) -> bool {
    NoteTab::ALL.iter().any(|tab| tab.note(path).is_some())
}

pub fn tab_label(path: &str) -> Option<String> {
    NoteTab::ALL.iter().find_map(|tab| {
        let title = tree::title(tab.note(path)?);
        Some(match tab {
            NoteTab::History => format!("History \u{b7} {title}"),
            NoteTab::Pages => format!("Pages of {title}"),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_names_its_note() {
        for tab in NoteTab::ALL {
            let path = tab.path("Docs/C.md");
            assert_eq!(tab.note(&path), Some("Docs/C.md"));
            assert!(is_note_tab(&path));
            assert_eq!(note_of(&path), "Docs/C.md");
            assert_eq!(tab.note(&tab.path("")), None);
        }
        for other in ["Docs/C.md", "@tasks/today", "@graph"] {
            assert!(!is_note_tab(other), "{other}");
            assert_eq!((note_of(other), tab_label(other)), (other, None));
        }
        let label = |tab: NoteTab| tab_label(&tab.path("Docs/C.md")).unwrap();
        assert_eq!(label(NoteTab::History), "History \u{b7} C");
        assert_eq!(label(NoteTab::Pages), "Pages of C");
    }
}
