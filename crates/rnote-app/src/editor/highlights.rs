//! What the `highlights` blocks show. The window reads it off the UI thread; a block asks
//! again when the vault's revision moves and keeps what it has until the answer comes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rnote_pdf::PdfHighlight;
use tokio::sync::mpsc::UnboundedSender;

/// The most blocks kept; past it they are all read again.
const CACHE_CAP: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum HighlightsData {
    Loading,
    /// The note links no PDF and the block names none.
    NoPdf,
    NotFound,
    /// The highlights of the PDF at the vault path `pdf`, in page order.
    Found {
        pdf: String,
        list: Vec<PdfHighlight>,
    },
}

/// One block to read: the fence's `source` in the note at `note_path`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HighlightKey {
    pub note_path: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct HighlightRequest {
    pub key: HighlightKey,
    pub rev: u64,
}

type Cache = HashMap<HighlightKey, (u64, Arc<HighlightsData>)>;

/// The blocks of one window, shared by its editors.
#[derive(Debug, Clone)]
pub struct Highlights {
    cache: Rc<RefCell<Cache>>,
    send: UnboundedSender<HighlightRequest>,
}

impl Highlights {
    pub fn new(send: UnboundedSender<HighlightRequest>) -> Self {
        Self {
            cache: Rc::default(),
            send,
        }
    }

    /// Drops block sources and rejects answers still on the way.
    pub(crate) fn clear(&self) {
        self.cache.borrow_mut().clear();
    }

    /// What the block shows at revision `rev`; asks for a read when that is newer.
    pub fn get(&self, rev: u64, note_path: &str, source: &str) -> Arc<HighlightsData> {
        let key = HighlightKey {
            note_path: note_path.into(),
            source: source.into(),
        };
        let mut cache = self.cache.borrow_mut();
        if let Some((at, data)) = cache.get_mut(&key) {
            if *at != rev {
                *at = rev;
                let _ = self.send.send(HighlightRequest { key, rev });
            }
            return data.clone();
        }
        if cache.len() >= CACHE_CAP {
            cache.clear();
        }
        let data = Arc::new(HighlightsData::Loading);
        cache.insert(key.clone(), (rev, data.clone()));
        let _ = self.send.send(HighlightRequest { key, rev });
        data
    }

    /// Keeps the answer of `request` unless a newer one is on the way. True when the
    /// block now shows something else.
    pub fn finish(&self, request: &HighlightRequest, data: HighlightsData) -> bool {
        match self.cache.borrow_mut().get_mut(&request.key) {
            Some((rev, old)) if *rev == request.rev && **old != data => {
                *old = Arc::new(data);
                true
            }
            _ => false,
        }
    }
}
