//! The vault's note paths in one text buffer. A 100k-note vault keeps one list,
//! shared by `Arc` between the vault, the tree cache and the finder, and reads it
//! from JSON with no allocation per path.

use std::fmt;
use std::ops::{Index, Range};

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// A list of paths, kept as one string and the end offset of each path.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Paths {
    text: String,
    ends: Vec<u32>,
}

impl Paths {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&str> {
        let end = *self.ends.get(i)? as usize;
        let start = match i {
            0 => 0,
            _ => self.ends[i - 1] as usize,
        };
        Some(&self.text[start..end])
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator + Clone {
        (0..self.len()).map(|i| &self[i])
    }

    /// The list must be sorted by bytes, as the engine lists it.
    pub fn contains(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    pub fn push(&mut self, path: &str) {
        self.text.push_str(path);
        let end = u32::try_from(self.text.len()).expect("paths over 4 GB");
        self.ends.push(end);
    }

    /// The list without the spare capacity that growing it left.
    fn shrunk(mut self) -> Paths {
        self.text.shrink_to_fit();
        self.ends.shrink_to_fit();
        self
    }

    /// Drops the last path.
    fn pop(&mut self) {
        if self.is_empty() {
            return;
        }
        self.ends.pop();
        let end = self.ends.last().map_or(0, |&e| e as usize);
        self.text.truncate(end);
    }

    fn start(&self, i: usize) -> usize {
        match i {
            0 => 0,
            _ => self.ends[i - 1] as usize,
        }
    }

    /// The first index of `within` where `pred` turns false; `pred` must hold for a
    /// leading run of `within` and not after it.
    fn partition_point(&self, within: Range<usize>, pred: impl Fn(&str) -> bool) -> usize {
        let (mut lo, mut hi) = (within.start, within.end);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pred(&self[mid]) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// The paths of `within` that start with `prefix`. The list must be sorted by
    /// bytes, as the engine lists it, so they are one range.
    pub fn prefix_range(&self, within: Range<usize>, prefix: &str) -> Range<usize> {
        let lo = self.partition_point(within.clone(), |p| p < prefix);
        let hi = self.partition_point(lo..within.end, |p| p.starts_with(prefix));
        lo..hi
    }

    /// Where `path` is in a list sorted by bytes.
    fn find(&self, path: &str) -> Option<usize> {
        let i = self.partition_point(0..self.len(), |p| p < path);
        (self.get(i) == Some(path)).then_some(i)
    }

    /// A copy with `path` at its place in byte order. One copy of the text, no sort.
    pub fn with_inserted(&self, path: &str) -> Paths {
        let i = self.partition_point(0..self.len(), |p| p < path);
        let at = self.start(i);
        let mut text = String::with_capacity(self.text.len() + path.len());
        text.push_str(&self.text[..at]);
        text.push_str(path);
        text.push_str(&self.text[at..]);
        let add = u32::try_from(path.len()).expect("paths over 4 GB");
        let mut ends = Vec::with_capacity(self.ends.len() + 1);
        ends.extend_from_slice(&self.ends[..i]);
        ends.push(u32::try_from(at + path.len()).expect("paths over 4 GB"));
        ends.extend(self.ends[i..].iter().map(|e| e + add));
        Paths { text, ends }
    }

    /// A copy with every path under `folder` removed (returns a clone when `folder` is empty).
    pub fn without_folder(&self, folder: &str) -> Paths {
        if folder.is_empty() {
            return self.clone();
        }
        let prefix = format!("{folder}/");
        self.iter()
            .filter(|p| *p != folder && !p.starts_with(&prefix))
            .collect()
    }

    /// A copy without `path`, or `None` when the list does not hold it.
    pub fn with_removed(&self, path: &str) -> Option<Paths> {
        let i = self.find(path)?;
        let (at, end) = (self.start(i), self.ends[i] as usize);
        let mut text = String::with_capacity(self.text.len() - path.len());
        text.push_str(&self.text[..at]);
        text.push_str(&self.text[end..]);
        let cut = u32::try_from(path.len()).expect("paths over 4 GB");
        let mut ends = Vec::with_capacity(self.ends.len() - 1);
        ends.extend_from_slice(&self.ends[..i]);
        ends.extend(self.ends[i + 1..].iter().map(|e| e - cut));
        Some(Paths { text, ends })
    }

    /// A copy with `from` renamed to `to` at its place, or `None` when the list does
    /// not hold `from`.
    pub fn with_renamed(&self, from: &str, to: &str) -> Option<Paths> {
        Some(self.with_removed(from)?.with_inserted(to))
    }
}

impl Index<usize> for Paths {
    type Output = str;

    fn index(&self, i: usize) -> &str {
        match self.get(i) {
            Some(p) => p,
            None => panic!("path {i} of {}", self.len()),
        }
    }
}

impl<S: AsRef<str>> FromIterator<S> for Paths {
    fn from_iter<I: IntoIterator<Item = S>>(it: I) -> Paths {
        let mut p = Paths::default();
        for s in it {
            p.push(s.as_ref());
        }
        p.shrunk()
    }
}

impl fmt::Debug for Paths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Serialize for Paths {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

/// Reads one JSON string onto the end of a `Paths`.
struct Push<'a>(&'a mut Paths);

impl<'de> DeserializeSeed<'de> for Push<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for Push<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a path")
    }

    fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<(), E> {
        self.0.push(s);
        Ok(())
    }
}

struct PathsVisitor;

impl<'de> Visitor<'de> for PathsVisitor {
    type Value = Paths;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of paths")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Paths, A::Error> {
        let mut p = Paths::default();
        while seq.next_element_seed(Push(&mut p))?.is_some() {}
        Ok(p.shrunk())
    }
}

impl<'de> Deserialize<'de> for Paths {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Paths, D::Error> {
        d.deserialize_seq(PathsVisitor)
    }
}

/// The notes of a `list` reply, in its order: the `path` of each row that names a
/// note. Other files and the other fields stay out.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NoteList(pub Paths);

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Field {
    Path,
    #[serde(other)]
    Other,
}

/// Reads one row of a `list` reply and keeps its path when it names a note.
struct Row<'a>(&'a mut Paths);

impl<'de> DeserializeSeed<'de> for Row<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Row<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list row")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut found = false;
        while let Some(k) = map.next_key::<Field>()? {
            match k {
                Field::Path if !found => {
                    map.next_value_seed(Push(self.0))?;
                    found = true;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if !found {
            return Err(serde::de::Error::missing_field("path"));
        }
        let last = &self.0[self.0.len() - 1];
        if last.is_empty() || last.split('/').any(|s| s.starts_with('.')) {
            self.0.pop();
        }
        Ok(())
    }
}

struct NoteListVisitor;

impl<'de> Visitor<'de> for NoteListVisitor {
    type Value = NoteList;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list reply")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<NoteList, A::Error> {
        let mut p = Paths::default();
        while seq.next_element_seed(Row(&mut p))?.is_some() {}
        Ok(NoteList(p.shrunk()))
    }
}

impl<'de> Deserialize<'de> for NoteList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<NoteList, D::Error> {
        d.deserialize_seq(NoteListVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Paths {
        v.iter().collect()
    }

    #[test]
    fn keeps_each_path_and_its_order() {
        let ps = p(&["", "b.md", "d/a.md"]);
        assert_eq!(ps.len(), 3);
        assert_eq!(ps.iter().collect::<Vec<_>>(), ["", "b.md", "d/a.md"]);
        assert_eq!(&ps[2], "d/a.md");
        assert_eq!(ps.get(3), None);
        assert!(ps.contains("d/a.md") && !ps.contains("d/a"));
        assert!(Paths::default().is_empty());
    }

    #[test]
    fn edits_keep_a_list_sorted_as_a_string_list_is() {
        let ps = p(&["Z.md", "a.md", "b.md"]);
        let ps = ps.with_inserted("c.md");
        assert_eq!(ps, p(&["Z.md", "a.md", "b.md", "c.md"]));
        let ps = ps.with_inserted("B.md");
        assert_eq!(ps, p(&["B.md", "Z.md", "a.md", "b.md", "c.md"]));
        let ps = ps.with_renamed("a.md", "x/y.md").unwrap();
        assert_eq!(ps, p(&["B.md", "Z.md", "b.md", "c.md", "x/y.md"]));
        assert!(ps.with_renamed("nope.md", "q.md").is_none());
        let ps = ps.with_removed("b.md").unwrap();
        assert_eq!(ps, p(&["B.md", "Z.md", "c.md", "x/y.md"]));
        assert!(ps.with_removed("b.md").is_none());
        let one = p(&["a.md"]).with_removed("a.md").unwrap();
        assert!(one.is_empty());
        assert_eq!(Paths::default().with_inserted("a.md"), p(&["a.md"]));
        assert_eq!(
            p(&["a.md", "\u{e9}.md"]).with_inserted("z.md"),
            p(&["a.md", "z.md", "\u{e9}.md"]),
            "byte order"
        );
    }

    #[test]
    fn a_prefix_is_one_range_of_a_sorted_list() {
        let ps = p(&["a.md", "d.md", "d/a.md", "d/e/b.md", "d0/x.md", "z.md"]);
        assert_eq!(ps.prefix_range(0..ps.len(), "d/"), 2..4);
        assert_eq!(ps.prefix_range(3..ps.len(), "d/"), 3..4);
        assert_eq!(ps.prefix_range(0..ps.len(), "q/"), 5..5);
        assert_eq!(ps.prefix_range(0..ps.len(), ""), 0..6);
    }

    #[test]
    fn json_round_trip_with_escapes() {
        let ps = p(&["a.md", "q\"uote\u{e9}.md", "d/b.md"]);
        let json = serde_json::to_string(&ps).unwrap();
        assert_eq!(json, "[\"a.md\",\"q\\\"uote\u{e9}.md\",\"d/b.md\"]");
        let back: Paths = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ps);
        assert!(serde_json::from_str::<Paths>("[1]").is_err());
    }

    #[test]
    fn without_folder_skips_exact_folder_only() {
        let ps = p(&[
            "attachments/a.png",
            "attachments/sub/b.png",
            "attachments2/keep.md",
            "Design.md",
        ]);
        assert_eq!(
            ps.without_folder("attachments"),
            p(&["attachments2/keep.md", "Design.md"])
        );
        assert_eq!(ps.without_folder(""), ps);
    }

    #[test]
    fn list_reply_keeps_all_vault_files() {
        let json = r#"[{"path":"a.md","size":3,"mtime_ns":1},{"path":"Arch.rboard","size":42,"mtime_ns":2},{"path":"img/x.png","size":9,"mtime_ns":3},{"size":1,"path":"Dir/b.md","extra":{"k":[1]}}]"#;
        let got: NoteList = serde_json::from_str(json).unwrap();
        assert_eq!(got.0, p(&["a.md", "Arch.rboard", "img/x.png", "Dir/b.md"]));
        assert!(serde_json::from_str::<NoteList>(r#"[{"size":1}]"#).is_err());
        let json = r#"[{"path":"README.MD"},{"path":""},{"path":".env"},{"path":"d/.md"},{"path":"notes.typ"}]"#;
        let got: NoteList = serde_json::from_str(json).unwrap();
        assert_eq!(got.0, p(&["README.MD", "notes.typ"]));
    }
}
