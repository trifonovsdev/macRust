//! "Search with subfolders": the listing is replaced by what a background walk
//! of the current folder finds. Results are named by their relative path, so
//! opening, deleting and the rest work on them unchanged.

use super::{Action, Browser, Load, Press, looks_like_path};
use crate::files::layout::View;
use crate::files::model::{self, Entry};

#[derive(Default)]
pub(in crate::files) struct Deep {
    /// The user chose "with subfolders".
    pub wanted: bool,
    /// The query the listing currently holds results for.
    pub query: Option<String>,
    id: u64,
    pub running: bool,
    pub truncated: bool,
    /// A repeated search collects here and replaces the results in one step.
    again: Option<Vec<Entry>>,
    restart: bool,
    /// The column view can't show results; come back to it afterwards.
    pub(super) columns: bool,
}

/// What the host must do about the search.
#[derive(Debug, PartialEq)]
pub enum SearchCommand {
    Start { id: u64, root: String, query: String, hidden: bool },
    /// Cancel and list this folder again.
    Stop(String),
}

impl Browser {
    /// Whether the listing holds search results rather than the folder.
    pub fn searching_deep(&self) -> bool {
        self.deep.query.is_some()
    }

    /// Whether the scope bar shows: something is typed in the search field.
    pub(in crate::files) fn scope_shown(&self) -> bool {
        let t = self.search.text();
        !t.trim().is_empty() && !looks_like_path(t.trim())
    }

    pub(super) fn set_scope(&mut self, subfolders: bool) {
        self.deep.wanted = subfolders;
        self.rename = None;
        self.dirty = true;
    }

    /// F5 or our own file operation: run the same search again.
    pub fn search_again(&mut self) {
        self.deep.restart = self.searching_deep();
    }

    /// Call after every event.
    pub fn search_command(&mut self) -> Option<SearchCommand> {
        let text = self.search.text().trim().to_lowercase();
        let want = (self.deep.wanted && self.scope_shown() && !self.path.is_empty()).then_some(text);
        let restart = std::mem::take(&mut self.deep.restart);
        if want == self.deep.query && !(restart && want.is_some()) {
            return None;
        }
        let same = want == self.deep.query;
        let was = self.deep.query.is_some();
        self.deep.query = want.clone();
        self.deep.truncated = false;
        self.deep.again = None;
        self.deep.running = want.is_some();
        self.deep.id += 1;
        self.dirty = true;
        match want {
            Some(query) => {
                if same {
                    self.deep.again = Some(Vec::new());
                } else {
                    if !was && self.view == View::Columns {
                        self.deep.columns = true;
                        self.view = View::List;
                    }
                    self.clear_results();
                }
                Some(SearchCommand::Start { id: self.deep.id, root: self.path.clone(), query, hidden: self.list.show_hidden })
            }
            None => {
                if std::mem::take(&mut self.deep.columns) && self.view == View::List {
                    self.view = View::Columns;
                }
                self.clear_results();
                self.deep.wanted &= self.scope_shown();
                if !self.deep.wanted {
                    let t = self.search.text();
                    self.list.set_filter(&t);
                }
                Some(SearchCommand::Stop(self.path.clone()))
            }
        }
    }

    fn clear_results(&mut self) {
        self.list.clear();
        self.load = Load::Loading;
        self.scroll = 0.0;
        self.target = 0.0;
        self.rename = None;
        self.press = None::<Press>;
        self.slow_rename = None;
    }

    /// Matches from the walk; `done` carries whether the cap cut it short.
    pub fn search_results(&mut self, id: u64, mut entries: Vec<Entry>, kinds: Vec<(String, String)>, done: Option<bool>) {
        if id != self.deep.id || !self.searching_deep() {
            return;
        }
        self.list.kinds.map.extend(kinds);
        if let Some(again) = &mut self.deep.again {
            again.append(&mut entries);
        } else if !entries.is_empty() {
            self.list.extend(entries);
        }
        if let Some(truncated) = done {
            if let Some(all) = self.deep.again.take() {
                self.list.set_entries(all);
                self.clamp_scroll();
            }
            self.deep.running = false;
            self.deep.truncated = truncated;
            self.load = Load::Done;
            self.apply_pending_select();
        }
        self.dirty = true;
    }

    /// Rename of an item found in a subfolder: the field holds its own name.
    pub(super) fn rename_action(&mut self, name: &str, to: String) -> Vec<Action> {
        let selected = match model::parent(name) {
            Some(dir) => model::join(&dir, &to),
            None => to.clone(),
        };
        self.select_after_gone = Some(name.to_string());
        self.select_when_seen = Some((selected, false));
        vec![Action::Rename { path: model::join(&self.path, name), to }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::strings::FileStrings;
    use crate::files::view::vk;
    use crate::Mods;
    use std::rc::Rc;

    fn file(n: &str) -> Entry {
        Entry::new(n, false, 1, 0, 0)
    }

    fn browser() -> Browser {
        let mut b = Browser::new(&FileStrings::EN, Rc::new(crate::files::art::Art::new()), 1000.0, 600.0, 1.0);
        let _ = b.navigate("C:\\a");
        b.loaded(vec![file("cat.txt"), file("dog.txt")], vec![], true, None);
        b.key(vk::F, Mods { ctrl: true, ..Mods::default() });
        b
    }

    #[test]
    fn results_stream_in_and_act_on_their_real_paths() {
        let mut b = browser();
        for c in "cat".chars() {
            b.char(c);
        }
        assert_eq!(b.list.len(), 1);
        assert!(b.search_command().is_none());
        b.set_scope(true);
        let Some(SearchCommand::Start { id, root, query, .. }) = b.search_command() else { panic!() };
        assert_eq!((root.as_str(), query.as_str()), ("C:\\a", "cat"));
        assert!(b.search_command().is_none());
        b.search_results(id - 1, vec![file("stale")], vec![], None);
        b.search_results(id, vec![file("cat.txt")], vec![], None);
        b.search_results(id, vec![file("sub\\cat.md")], vec![], Some(false));
        assert_eq!(b.list.len(), 2);
        b.key(vk::DOWN, Mods::default());
        let p = b.list.position_of("sub\\cat.md").unwrap();
        b.list.select_only(p);
        assert_eq!(b.selected_paths(), ["C:\\a\\sub\\cat.md"]);
        b.begin_rename(p);
        assert_eq!(b.renaming().unwrap().1.selected_text(), "cat");
        b.char('x');
        let a = b.commit_rename();
        assert_eq!(a, [Action::Rename { path: "C:\\a\\sub\\cat.md".into(), to: "x.md".into() }]);
        // A repeated search keeps the old results until it is complete.
        b.search_again();
        let Some(SearchCommand::Start { id, .. }) = b.search_command() else { panic!() };
        assert_eq!(b.list.len(), 2);
        b.search_results(id, vec![file("sub\\x.md")], vec![], Some(false));
        assert_eq!(b.selected_paths(), ["C:\\a\\sub\\x.md"]);
        b.toggle_hidden();
        assert!(matches!(b.search_command(), Some(SearchCommand::Start { hidden: true, .. })));
    }

    #[test]
    fn leaving_the_search_lists_the_folder_again() {
        let mut b = browser();
        let _ = b.set_view(View::Columns);
        b.search_focus = true;
        b.char('c');
        b.set_scope(true);
        assert!(matches!(b.search_command(), Some(SearchCommand::Start { .. })));
        assert_eq!(b.view, View::List);
        b.key(vk::ESCAPE, Mods::default());
        assert_eq!(b.search_command(), Some(SearchCommand::Stop("C:\\a".into())));
        assert_eq!(b.view, View::Columns);
        assert!(!b.searching_deep() && b.list.filter().is_empty());
    }
}
