//! Undo for what was done in one window: rename, move, new folder, duplicate.
//! Nothing is ever deleted for good: what was created goes to the Recycle Bin,
//! and every step is checked against the disk first.

use super::model::same_path;

/// Enough to tell whether an item is still the one the operation left behind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub dir: bool,
    /// Bytes of a file; number of items in a folder.
    pub len: u64,
    /// Modification time of a file; 0 for folders, whose time changes with
    /// every item moved in or out.
    pub modified: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    Moved { from: String, to: String, stamp: Stamp },
    Created { path: String, stamp: Stamp },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Undo {
    Move { from: String, to: String },
    /// To the Recycle Bin, after every move.
    Recycle(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    Missing(String),
    Changed(String),
    /// Something is now at the original path.
    Occupied(String),
}

/// The reverse of one operation's steps, or why it must not be done. All or
/// nothing: one failed check refuses the whole operation.
pub fn plan(steps: &[Step], probe: impl Fn(&str) -> Option<Stamp>) -> Result<Vec<Undo>, Refusal> {
    let mut moves = Vec::new();
    let mut recycles = Vec::new();
    for step in steps.iter().rev() {
        let (now, stamp) = match step {
            Step::Moved { to, stamp, .. } => (to, stamp),
            Step::Created { path, stamp } => (path, stamp),
        };
        match probe(now) {
            None => return Err(Refusal::Missing(now.clone())),
            Some(s) if s != *stamp => return Err(Refusal::Changed(now.clone())),
            Some(_) => {}
        }
        match step {
            Step::Moved { from, to, .. } => {
                // A change of letter case finds "itself" at the old path.
                if !same_path(from, to) && probe(from).is_some() {
                    return Err(Refusal::Occupied(from.clone()));
                }
                moves.push(Undo::Move { from: to.clone(), to: from.clone() });
            }
            Step::Created { path, .. } => recycles.push(Undo::Recycle(path.clone())),
        }
    }
    moves.extend(recycles);
    Ok(moves)
}

const DEPTH: usize = 50;

#[derive(Default, Debug)]
pub struct Stack(Vec<Vec<Step>>);

impl Stack {
    pub fn push(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        if self.0.len() == DEPTH {
            self.0.remove(0);
        }
        self.0.push(steps);
    }

    pub fn pop(&mut self) -> Option<Vec<Step>> {
        self.0.pop()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Finder's name for a duplicate: "photo copy.png", "photo copy 2.png".
pub fn duplicate_name(name: &str, dir: bool, word: &str, taken: impl Fn(&str) -> bool) -> String {
    let ext = if dir { "" } else { super::model::extension(name) };
    let (stem, dot) = if ext.is_empty() { (name, String::new()) } else { (&name[..name.len() - ext.len() - 1], format!(".{ext}")) };
    let first = format!("{stem} {word}{dot}");
    if !taken(&first) {
        return first;
    }
    (2..10_000).map(|i| format!("{stem} {word} {i}{dot}")).find(|n| !taken(n)).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const F: Stamp = Stamp { dir: false, len: 3, modified: 7 };

    fn disk(items: &[(&str, Stamp)]) -> impl Fn(&str) -> Option<Stamp> {
        let m: HashMap<String, Stamp> = items.iter().map(|(p, s)| (p.to_lowercase(), *s)).collect();
        move |p: &str| m.get(&p.to_lowercase()).copied()
    }

    #[test]
    fn moves_back_only_when_nothing_changed() {
        let steps = [Step::Moved { from: "C:\\a".into(), to: "C:\\b".into(), stamp: F }];
        assert_eq!(plan(&steps, disk(&[("C:\\b", F)])), Ok(vec![Undo::Move { from: "C:\\b".into(), to: "C:\\a".into() }]));
        assert_eq!(plan(&steps, disk(&[])), Err(Refusal::Missing("C:\\b".into())));
        assert_eq!(plan(&steps, disk(&[("C:\\b", Stamp { len: 4, ..F })])), Err(Refusal::Changed("C:\\b".into())));
        assert_eq!(plan(&steps, disk(&[("C:\\b", F), ("C:\\a", F)])), Err(Refusal::Occupied("C:\\a".into())));
        let case = [Step::Moved { from: "C:\\a".into(), to: "C:\\A".into(), stamp: F }];
        assert!(plan(&case, disk(&[("C:\\A", F)])).is_ok());
    }

    #[test]
    fn a_new_folder_with_items_empties_before_it_is_recycled() {
        let folder = Stamp { dir: true, len: 1, modified: 0 };
        let steps = [
            Step::Created { path: "C:\\n".into(), stamp: folder },
            Step::Moved { from: "C:\\x".into(), to: "C:\\n\\x".into(), stamp: F },
        ];
        let got = plan(&steps, disk(&[("C:\\n", folder), ("C:\\n\\x", F)])).unwrap();
        assert_eq!(got, [Undo::Move { from: "C:\\n\\x".into(), to: "C:\\x".into() }, Undo::Recycle("C:\\n".into())]);
        // The user put something else in: nothing is touched.
        let full = Stamp { len: 2, ..folder };
        assert!(plan(&steps, disk(&[("C:\\n", full), ("C:\\n\\x", F)])).is_err());
    }

    #[test]
    fn duplicate_names() {
        let none = |_: &str| false;
        assert_eq!(duplicate_name("photo.png", false, "copy", none), "photo copy.png");
        assert_eq!(duplicate_name("v1.2", true, "copy", none), "v1.2 copy");
        assert_eq!(duplicate_name(".env", false, "копия", none), ".env копия");
        assert_eq!(duplicate_name("a.txt", false, "copy", |n| n == "a copy.txt" || n == "a copy 2.txt"), "a copy 3.txt");
    }

    #[test]
    fn stack_is_bounded() {
        let mut s = Stack::default();
        s.push(Vec::new());
        assert!(s.is_empty());
        for i in 0..60 {
            s.push(vec![Step::Created { path: format!("{i}"), stamp: F }]);
        }
        assert_eq!(s.0.len(), DEPTH);
    }
}
