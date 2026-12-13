//! The vault's note paths in one text buffer. A 100k-note vault keeps one list,
//! shared by `Arc` between the vault, the tree cache and the finder, and reads it
//! from JSON with no allocation per path.

use std::fmt;
use std::ops::Index;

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

    pub fn contains(&self, path: &str) -> bool {
        self.iter().any(|p| p == path)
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

    /// The list with `edit` applied, then sorted, as `Vec<String>::sort` orders it.
    fn rebuilt<'a>(&'a self, edit: impl FnOnce(&mut Vec<&'a str>)) -> Paths {
        let mut v: Vec<&str> = self.iter().collect();
        edit(&mut v);
        v.sort_unstable();
        v.into_iter().collect()
    }

    /// Adds `path` and sorts the list.
    pub fn insert_sorted(&mut self, path: &str) {
        *self = self.rebuilt(|v| v.push(path));
    }

    /// Renames the first `from` to `to` and sorts the list; false when `from` is not in it.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let Some(i) = self.iter().position(|p| p == from) else {
            return false;
        };
        *self = self.rebuilt(|v| v[i] = to);
        true
    }

    /// Removes the first `path`; false when it is not in the list.
    pub fn remove(&mut self, path: &str) -> bool {
        let Some(i) = self.iter().position(|p| p == path) else {
            return false;
        };
        let mut v: Vec<&str> = self.iter().collect();
        v.remove(i);
        *self = v.into_iter().collect();
        true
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
        if !crate::sidebar::tree::is_note(&self.0[self.0.len() - 1]) {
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
        let ps = p(&["b.md", "", "d/a.md"]);
        assert_eq!(ps.len(), 3);
        assert_eq!(ps.iter().collect::<Vec<_>>(), ["b.md", "", "d/a.md"]);
        assert_eq!(&ps[2], "d/a.md");
        assert_eq!(ps.get(3), None);
        assert!(ps.contains("d/a.md") && !ps.contains("d/a"));
        assert!(Paths::default().is_empty());
    }

    #[test]
    fn edits_sort_as_a_string_list_does() {
        let mut ps = p(&["b.md", "a.md", "Z.md"]);
        ps.insert_sorted("c.md");
        assert_eq!(ps, p(&["Z.md", "a.md", "b.md", "c.md"]));
        assert!(ps.rename("a.md", "x/y.md"));
        assert_eq!(ps, p(&["Z.md", "b.md", "c.md", "x/y.md"]));
        assert!(!ps.rename("nope.md", "q.md"));
        assert!(ps.remove("b.md"));
        assert_eq!(ps, p(&["Z.md", "c.md", "x/y.md"]));
        assert!(!ps.remove("b.md"));
        let mut one = p(&["a.md"]);
        assert!(one.remove("a.md"));
        assert!(one.is_empty());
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
    fn list_reply_keeps_only_notes() {
        let json = r#"[{"path":"a.md","size":3,"mtime_ns":1},{"path":"img/x.png","size":9,"mtime_ns":2},{"size":1,"path":"Dir/b.md","extra":{"k":[1]}}]"#;
        let got: NoteList = serde_json::from_str(json).unwrap();
        assert_eq!(got.0, p(&["a.md", "Dir/b.md"]));
        assert!(serde_json::from_str::<NoteList>(r#"[{"size":1}]"#).is_err());
    }
}
