mod card;
use super::*;
use rnote_client::proto::{Event, Op};
use rnote_core::fold;
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, PartialEq, Eq)]
struct Reader {
    conn: u64,
    agent: String,
    keyed: bool,
    path: String,
}

#[derive(Clone)]
struct Card {
    id: String,
    reader: Reader,
    /// Whether it showed "Allow", and since when.
    shown: Cell<Option<(bool, Instant)>>,
}

struct Grant {
    reader: Reader,
    window: EntityId,
    editor: EntityId,
}

#[derive(Default)]
pub(super) struct Access {
    waiting: VecDeque<Card>,
    grants: Vec<Grant>,
    denied: HashMap<String, Option<Instant>>,
}

impl Access {
    fn grant(&self, reader: &Reader) -> Option<&Grant> {
        self.grants.iter().find(|g| &g.reader == reader)
    }

    fn deny(&mut self, id: &str, until: Option<Instant>) {
        let Some(card) = self.waiting.front().filter(|c| c.id == id) else {
            return;
        };
        let path = fold(&card.reader.path).into_owned();
        self.waiting.retain(|c| fold(&c.reader.path) != path);
        self.grants.retain(|g| fold(&g.reader.path) != path);
        self.denied.insert(path, until);
    }

    /// Adds a card, at most one for each connection. False when the owner said no before.
    fn ask(&mut self, id: String, reader: Reader, now: Instant) -> bool {
        self.denied.retain(|_, until| until.is_none_or(|t| now < t));
        if self.denied.contains_key(fold(&reader.path).as_ref()) {
            return false;
        }
        if self.grant(&reader).is_none()
            && !self.waiting.iter().any(|c| c.reader.conn == reader.conn)
        {
            self.waiting.push_back(Card {
                id,
                reader,
                shown: Cell::default(),
            });
        }
        true
    }

    fn allow(&mut self, id: &str, window: EntityId, editor: EntityId) -> bool {
        if self.waiting.front().is_none_or(|c| c.id != id) {
            return false;
        }
        let Some(card) = self.waiting.pop_front() else {
            return false;
        };
        self.grants.push(Grant {
            reader: card.reader,
            window,
            editor,
        });
        true
    }

    fn stop(&mut self, editor: EntityId) {
        self.grants.retain(|g| g.editor != editor);
    }

    fn leave(&mut self, window: EntityId) {
        self.grants.retain(|g| g.window != window);
    }

    fn disconnect(&mut self, conn: u64) {
        self.grants.retain(|g| g.reader.conn != conn);
        self.waiting.retain(|c| c.reader.conn != conn);
    }

    pub(super) fn forget(&mut self, change: &PathChange) {
        let (from, to) = match change {
            PathChange::Deleted(path) => (path, path),
            PathChange::Moved(from, to) => (from, to),
        };
        let (from, to) = (fold(from), fold(to));
        let affected = |reader: &Reader| {
            let path = fold(&reader.path);
            rnote_core::is_at_or_in(&path, &from) || rnote_core::is_at_or_in(&path, &to)
        };
        self.grants.retain(|g| !affected(&g.reader));
        self.waiting.retain(|c| !affected(&c.reader));
    }
}

impl Session {
    pub(super) fn lock(&mut self) {
        let mut denied = std::mem::take(&mut self.access.denied);
        denied.retain(|_, until| until.is_some());
        *self = Self::default();
        self.access.denied = denied;
    }

    pub(crate) fn drop_readers(&mut self) {
        self.access.waiting.clear();
        self.access.grants.clear();
    }

    pub(crate) fn leave(&mut self, window: EntityId) {
        self.access.leave(window);
    }
}

impl Vault {
    pub(crate) fn agent_left(&mut self, conn: u64, cx: &mut Context<Self>) {
        self.secrets.access.disconnect(conn);
        cx.notify();
    }

    pub(super) fn stop_readers(&mut self, editor: EntityId, cx: &mut Context<Self>) {
        self.secrets.access.stop(editor);
        cx.notify();
    }

    pub(crate) fn secret_read(&mut self, event: Event, cx: &mut Context<Self>) -> Option<Op> {
        let Event::SecretRead {
            id,
            conn,
            agent,
            keyed,
            path,
        } = event
        else {
            return None;
        };
        let reader = Reader {
            conn,
            agent,
            keyed,
            path,
        };
        if let Some(grant) = self.secrets.access.grant(&reader) {
            if self.remaining(cx).is_zero() {
                self.secrets.drop_readers();
                cx.notify();
                return None;
            }
            let window = self.windows().find(|w| w.entity_id() == grant.window)?;
            let (_, note) = window
                .read(cx)
                .secrets
                .open
                .iter()
                .find(|((_, path), note)| {
                    *path == reader.path && note.view.entity_id() == grant.editor
                })?;
            return Some(Op::SecretText {
                id,
                text: Some(note.view.read(cx).text().into()),
            });
        }
        let now = cx.background_executor().now();
        if !self.secrets.access.ask(id.clone(), reader, now) {
            return Some(Op::SecretText { id, text: None });
        }
        cx.notify();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(conn: u64) -> Reader {
        Reader {
            conn,
            agent: "claude".into(),
            keyed: true,
            path: "Diary.md.enc".into(),
        }
    }

    #[test]
    fn no_clears_queued_spellings_and_an_old_allow_cannot_grant_a_new_ask() {
        let mut a = Access::default();
        let now = Instant::now();
        let window = EntityId::from(1);
        let again = Reader {
            path: "diary.md.enc".into(),
            ..reader(2)
        };
        assert!(a.ask("a".into(), reader(1), now));
        assert!(a.ask("b".into(), again.clone(), now));
        a.deny("a", Some(now + Duration::from_secs(600)));
        assert!(!a.ask("c".into(), again.clone(), now));
        assert!(a.waiting.is_empty());
        assert!(a.ask("d".into(), again, now + Duration::from_secs(600)));
        assert!(!a.allow("a", window, EntityId::from(2)));
        assert!(a.allow("d", window, EntityId::from(2)));
    }

    #[gpui_kit::test]
    fn moving_a_folder_with_a_note_suffix_ends_access(cx: &mut gpui_kit::TestAppContext) {
        let vault = crate::workspace::windows::setup(cx);
        vault.update(cx, |v, cx| {
            let window = EntityId::from(1);
            let mut request = reader(1);
            request.path = "Old.md/Diary.md.enc".into();
            let access = &mut v.secrets.access;
            access.ask("one".into(), request.clone(), Instant::now());
            assert!(access.allow("one", window, EntityId::from(2)));
            let moved = crate::vault::tests::change(1, "move", "OLD.md", Some("New"));
            v.on_change(moved, true, cx);
            assert!(v.secrets.access.grant(&request).is_none());
        });
    }

    #[test]
    fn approval_binds_the_reader_and_ends_with_the_tab_window_path_or_connection() {
        let window = EntityId::from(11);
        let editor = EntityId::from(22);
        for end in 0..7 {
            let mut session = Session::default();
            let a = &mut session.access;
            a.ask("one".into(), reader(1), Instant::now());
            let other = Reader {
                path: "Other.md.enc".into(),
                ..reader(1)
            };
            a.ask("two".into(), other, Instant::now());
            assert_eq!(a.waiting.len(), 1);
            assert!(!a.allow("two", window, editor));
            assert!(a.allow("one", window, editor));
            assert!(a.grant(&reader(1)).is_some());
            for other in [
                reader(2),
                Reader {
                    agent: "other".into(),
                    ..reader(1)
                },
                Reader {
                    keyed: false,
                    ..reader(1)
                },
                Reader {
                    path: "Other.md.enc".into(),
                    ..reader(1)
                },
            ] {
                assert!(a.grant(&other).is_none());
            }
            match end {
                0 => a.stop(editor),
                1 => a.leave(window),
                2 => a.disconnect(1),
                3 => session.follow(&PathChange::Deleted(reader(1).path)),
                4 => session.follow(&PathChange::Moved(reader(1).path, "b.md.enc".into())),
                5 => session.lock(),
                _ => session.drop_readers(),
            }
            assert!(session.access.grant(&reader(1)).is_none());
        }
    }
}
