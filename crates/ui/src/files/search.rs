//! The walk behind "search with subfolders": breadth first (near matches come
//! first), cancellable, capped, and never through reparse points.

use std::collections::VecDeque;

use super::model::{self, Entry};

/// FILE_ATTRIBUTE_REPARSE_POINT: junctions and links, which can loop.
pub const ATTR_REPARSE: u32 = 0x400;
/// Results beyond this are not collected.
pub const CAP: usize = 5000;
/// Folders visited at most, so a search of a whole drive ends.
const FOLDERS: usize = 100_000;

pub struct Walk<'a> {
    /// Lower-case part of a name.
    pub query: &'a str,
    pub show_hidden: bool,
    pub cap: usize,
}

impl Walk<'_> {
    /// `read` lists a folder given relative to the root ("" is the root);
    /// `found` receives matches named by their relative path, folder by
    /// folder. True when the cap cut the search short.
    pub fn run(
        &self,
        cancelled: impl Fn() -> bool,
        mut read: impl FnMut(&str) -> Vec<Entry>,
        mut found: impl FnMut(Vec<Entry>),
    ) -> bool {
        let mut queue = VecDeque::from([String::new()]);
        let (mut count, mut visited) = (0, 0);
        while let Some(dir) = queue.pop_front() {
            if cancelled() {
                return false;
            }
            visited += 1;
            if visited > FOLDERS {
                return true;
            }
            let mut hits = Vec::new();
            for e in read(&dir) {
                if !self.show_hidden && e.hidden() {
                    continue;
                }
                let rel = if dir.is_empty() { e.name.clone() } else { model::join(&dir, &e.name) };
                if e.dir && e.attrs & ATTR_REPARSE == 0 {
                    queue.push_back(rel.clone());
                }
                if e.lower.contains(self.query) {
                    if count == self.cap {
                        found(hits);
                        return true;
                    }
                    count += 1;
                    hits.push(result(rel, e));
                }
            }
            if !hits.is_empty() {
                found(hits);
            }
        }
        false
    }
}

/// A found item: named by its relative path, typed by its own name.
fn result(rel: String, e: Entry) -> Entry {
    let lower = rel.to_lowercase();
    Entry { name: rel, lower, ..e }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(dir: &str) -> Vec<Entry> {
        let f = |n: &str| Entry::new(n, false, 1, 1, 0);
        let d = |n: &str, attrs| Entry::new(n, true, 0, 1, attrs);
        match dir {
            "" => vec![d("a.v2", 0), d("link", ATTR_REPARSE), d("secret", model::ATTR_HIDDEN), f("Cat.txt")],
            "a.v2" => vec![f("cat"), f("dog")],
            _ => vec![f("cat-never")],
        }
    }

    fn run(cap: usize, hidden: bool) -> (Vec<Entry>, bool) {
        let mut out = Vec::new();
        let cut = Walk { query: "cat", show_hidden: hidden, cap }.run(|| false, disk, |v| out.extend(v));
        (out, cut)
    }

    #[test]
    fn finds_in_subfolders_but_not_through_links() {
        let (out, cut) = run(CAP, false);
        let names: Vec<_> = out.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Cat.txt", "a.v2\\cat"]);
        // The folder's dot is not the file's extension.
        assert_eq!((out[0].ext.as_str(), out[1].ext.as_str()), ("txt", ""));
        assert!(!cut);
        assert_eq!(run(CAP, true).0.len(), 3);
    }

    #[test]
    fn capped_and_cancellable() {
        let (out, cut) = run(1, false);
        assert_eq!((out.len(), cut), (1, true));
        let mut reads = 0;
        Walk { query: "cat", show_hidden: false, cap: CAP }.run(|| true, |d| { reads += 1; disk(d) }, |_| {});
        assert_eq!(reads, 0);
    }
}
