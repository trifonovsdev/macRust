//! Column view (Miller columns). The browser's own folder and listing are the
//! focused column, so selection, rename, menus and file operations work there
//! exactly as in the other views. The folders above it, and the column of the
//! selected item to its right, are read-only listings the host fills in.

use std::collections::HashMap;

use super::{Browser, Hit, IconRequest, Load, Press};
use crate::files::layout::{self, Rect, View};
use crate::files::model::{self, Entry, Listing};

/// Folder columns held beyond the visible chain before the rest are dropped.
const CACHE_MAX: usize = 32;

#[derive(Default)]
pub(in crate::files) struct Column {
    pub list: Listing,
    loaded: bool,
    pending: bool,
    stale: bool,
    pub failed: bool,
    pub scroll: f32,
}

#[derive(Default)]
pub(in crate::files) struct Miller {
    /// Keyed by lower-cased path.
    cache: HashMap<String, Column>,
    pub scroll: f32,
    pub target: f32,
    /// The folder and selection the horizontal scroll last followed.
    shown: (String, Option<String>),
    /// The focused listing came from the cache; the real one is collecting.
    seeded: Option<Vec<Entry>>,
    /// Right arrow into a folder that is not listed yet.
    select_first: bool,
}

/// What the column right of the focused one shows.
#[derive(PartialEq, Debug)]
pub(in crate::files) enum Child {
    None,
    Folder(String),
    Preview,
}

fn key_of(path: &str) -> String {
    path.trim_end_matches('\\').to_lowercase()
}

impl Browser {
    /// The folders shown as columns, ending with the focused one. They start
    /// at the sidebar place the folder is under, else at its drive.
    pub fn column_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = model::crumbs(&self.path).into_iter().map(|c| c.0).collect();
        let places = self.sections.first().map(|s| s.places.as_slice()).unwrap_or_default();
        if let Some(i) = out.iter().rposition(|p| places.iter().any(|q| model::same_path(&q.path, p))) {
            out.drain(..i);
        }
        out
    }

    pub(in crate::files) fn child_column(&self) -> Child {
        match self.preview_entry() {
            Some(e) if e.dir => Child::Folder(model::join(&self.path, &e.name)),
            Some(_) => Child::Preview,
            None => Child::None,
        }
    }

    pub(in crate::files) fn column(&self, path: &str) -> Option<&Column> {
        self.miller.cache.get(&key_of(path))
    }

    fn column_w(&self) -> f32 {
        (layout::COLUMN_W * self.scale).round()
    }

    /// Column `i` in window pixels; `i` past the chain is the child column.
    pub fn column_rect(&self, i: usize) -> Rect {
        let c = self.frame().content;
        let w = self.column_w();
        let n = self.column_paths().len();
        let width = if i == n && self.child_column() == Child::Preview { (layout::PREVIEW_COLUMN_W * self.scale).round() } else { w };
        Rect::new(c.x + i as f32 * w - self.miller.scroll.round(), c.y, width, c.h)
    }

    /// The area of the focused listing: the content, or its column.
    pub(in crate::files) fn list_rect(&self) -> Rect {
        if self.view == View::Columns {
            self.column_rect(self.column_paths().len().saturating_sub(1))
        } else {
            self.frame().content
        }
    }

    fn max_hscroll(&self) -> f32 {
        let n = self.column_paths().len();
        let mut total = n as f32 * self.column_w();
        match self.child_column() {
            Child::Folder(_) => total += self.column_w(),
            Child::Preview => total += (layout::PREVIEW_COLUMN_W * self.scale).round(),
            Child::None => {}
        }
        (total - self.frame().content.w).max(0.0)
    }

    /// Keeps the newest column in view and returns the folders the host must
    /// list. Call after every event; cheap when nothing changed.
    pub fn column_requests(&mut self) -> Vec<String> {
        if self.view != View::Columns || self.path.is_empty() {
            return Vec::new();
        }
        let chain = self.column_paths();
        let child = self.child_column();
        let shown = (key_of(&self.path), match &child {
            Child::None => None,
            _ => self.preview_entry().map(|e| e.name.clone()),
        });
        // Never slide the columns from under a held button.
        if self.press.is_none() {
            let max = self.max_hscroll();
            if shown != self.miller.shown {
                if let Child::Folder(p) = &child
                    && let Some(c) = self.miller.cache.get_mut(&key_of(p))
                {
                    c.stale = true;
                }
                let first = self.miller.shown.0.is_empty();
                self.miller.shown = shown;
                self.miller.target = max;
                if first || self.reduce_motion {
                    self.miller.scroll = max;
                }
                self.dirty = true;
            }
            self.miller.target = self.miller.target.clamp(0.0, max);
            self.miller.scroll = self.miller.scroll.clamp(0.0, max);
        }
        let mut wanted = chain[..chain.len().saturating_sub(1)].to_vec();
        if let Child::Folder(p) = child {
            wanted.push(p);
        }
        let mut out = Vec::new();
        for path in wanted {
            let c = self.miller.cache.entry(key_of(&path)).or_default();
            c.list.set_sort(self.list.sort);
            c.list.set_show_hidden(self.list.show_hidden);
            if !c.pending && (!c.loaded || c.stale) {
                c.pending = true;
                c.stale = false;
                out.push(path);
            }
        }
        out
    }

    /// The listing of a column asked for by `column_requests`.
    pub fn column_loaded(&mut self, path: &str, entries: Vec<Entry>, kinds: Vec<(String, String)>, failed: bool) {
        self.list.kinds.map.extend(kinds);
        let sort = self.list.sort;
        let hidden = self.list.show_hidden;
        let Some(c) = self.miller.cache.get_mut(&key_of(path)) else { return };
        c.list.kinds.map = self.list.kinds.map.clone();
        c.list.kinds.folder = self.list.kinds.folder.clone();
        c.list.kinds.file = self.list.kinds.file.clone();
        c.list.sort = sort;
        c.list.show_hidden = hidden;
        c.list.set_entries(entries);
        c.loaded = true;
        c.pending = false;
        c.failed = failed;
        self.dirty = true;
    }

    /// The disk may have changed: list the columns again when next shown.
    pub(super) fn stale_columns(&mut self) {
        for c in self.miller.cache.values_mut() {
            c.stale = true;
        }
    }

    /// Before leaving a folder: keep its listing as a column, and show the
    /// next one from the cache until it is listed again.
    pub(super) fn leave_column(&mut self) {
        self.miller.seeded = None;
        self.miller.select_first = false;
        if self.view != View::Columns || self.path.is_empty() {
            return;
        }
        self.stale_columns();
        if self.load == Load::Done && self.list.filter().is_empty() && !self.searching_deep() {
            let c = self.miller.cache.entry(key_of(&self.path)).or_default();
            c.list.kinds.map = self.list.kinds.map.clone();
            c.list.kinds.folder = self.list.kinds.folder.clone();
            c.list.kinds.file = self.list.kinds.file.clone();
            c.list.sort = self.list.sort;
            c.list.show_hidden = self.list.show_hidden;
            c.list.set_entries(self.list.entries.clone());
            c.loaded = true;
            c.failed = false;
            // Where the column was scrolled.
            c.scroll = self.scroll;
        }
        if self.miller.cache.len() > CACHE_MAX {
            let chain: Vec<String> = self.column_paths().iter().map(|p| key_of(p)).collect();
            self.miller.cache.retain(|k, _| chain.contains(k));
        }
    }

    pub(super) fn seed_column(&mut self) {
        if self.view != View::Columns {
            return;
        }
        let Some(c) = self.miller.cache.get(&key_of(&self.path)).filter(|c| c.loaded && !c.failed) else { return };
        let (entries, scroll) = (c.list.entries.clone(), c.scroll);
        self.list.extend(entries);
        self.miller.seeded = Some(Vec::new());
        self.scroll = scroll;
        self.target = scroll;
        self.clamp_scroll();
    }

    /// While a seeded column is being listed, batches collect on the side and
    /// replace it in one step. Returns the batch when it should be appended.
    pub(super) fn collect_seeded(&mut self, mut entries: Vec<Entry>, done: bool) -> Vec<Entry> {
        let Some(got) = &mut self.miller.seeded else { return entries };
        got.append(&mut entries);
        if done && let Some(all) = self.miller.seeded.take() {
            self.list.set_entries(all);
            self.clamp_scroll();
        }
        Vec::new()
    }

    pub(super) fn apply_select_first(&mut self) {
        if self.miller.select_first && !self.list.is_empty() {
            self.miller.select_first = false;
            if self.list.selected_count() == 0 {
                self.list.select_only(0);
                self.ensure_visible(0);
            }
        }
    }

    /// Right arrow: into the selected folder, on its first item.
    pub(super) fn column_right(&mut self) -> Vec<super::Action> {
        let Child::Folder(path) = self.child_column() else { return Vec::new() };
        let out = self.navigate(&path);
        self.miller.select_first = true;
        self.apply_select_first();
        out
    }

    pub(super) fn column_hit(&self, x: f32, y: f32) -> Hit {
        let c = self.frame().content;
        let s = self.scale;
        let n = self.column_paths().len();
        let at = x - c.x + self.miller.scroll.round();
        let i = (at / self.column_w()).floor().max(0.0) as usize;
        if i + 1 == n {
            if let Some(t) = self.scrollbar()
                && x >= t.x - 4.0 * s
            {
                return Hit::Scrollbar;
            }
            return layout::row_at(y - c.y + self.scroll_y(), self.list.len(), s).map(Hit::Item).unwrap_or(Hit::Blank);
        }
        let path = match self.child_column() {
            _ if i < n => self.column_paths().get(i).cloned(),
            Child::Folder(p) if i == n => Some(p),
            Child::Preview if i == n => return Hit::None,
            _ => None,
        };
        let Some(path) = path else { return Hit::Blank };
        let row = self.column(&path).and_then(|col| layout::row_at(y - c.y + col.scroll.round(), col.list.len(), s));
        Hit::Column { col: i, row }
    }

    /// The folder column `i` lists, and the path and kind of its row.
    pub(super) fn column_target(&self, i: usize, row: Option<usize>) -> Option<(String, Option<(String, bool)>)> {
        let chain = self.column_paths();
        let path = match self.child_column() {
            _ if i < chain.len() => chain.get(i).cloned(),
            Child::Folder(p) if i == chain.len() => Some(p),
            _ => None,
        }?;
        let item = row.and_then(|r| self.column(&path)?.list.entry(r)).map(|e| (e.name.clone(), e.dir));
        Some((path, item))
    }

    /// A button on a row of another column: that column takes the focus with
    /// the row selected, and a drag can start from it.
    pub(super) fn focus_column(&mut self, col: usize, row: Option<usize>, x: f32, y: f32) -> Vec<super::Action> {
        let Some((path, item)) = self.column_target(col, row) else { return Vec::new() };
        let out = self.navigate(&path);
        if let Some((name, _)) = item {
            match self.list.position_of(&name) {
                Some(p) => {
                    self.list.select_only(p);
                    self.ensure_visible(p);
                    self.press = Some(Press::Item { name, x, y, solo: false, label: false, narrow: false });
                }
                None => {
                    self.select_after_gone = None;
                    self.select_when_seen = Some((name, false));
                }
            }
        }
        out
    }

    /// Wheel over a column that is not focused.
    pub(super) fn wheel_column(&mut self, col: usize, dy: f32) {
        let Some((path, _)) = self.column_target(col, None) else { return };
        let (h, s) = (self.frame().content.h, self.scale);
        if let Some(c) = self.miller.cache.get_mut(&key_of(&path)) {
            let max = (layout::list_height(c.list.len(), s) - h).max(0.0);
            c.scroll = (c.scroll + dy).clamp(0.0, max);
            self.dirty = true;
        }
    }

    /// Sideways wheel or Shift+wheel.
    pub fn hwheel(&mut self, dx: f32, smooth: bool) {
        if self.view != View::Columns || self.quick_look {
            return;
        }
        let smooth = smooth && !self.reduce_motion;
        let from = if smooth { self.miller.target } else { self.miller.scroll };
        self.miller.target = (from + dx).clamp(0.0, self.max_hscroll());
        if !smooth {
            self.miller.scroll = self.miller.target;
        }
        self.dirty = true;
    }

    /// Icons for the visible rows of the other columns.
    pub(super) fn column_icons(&self) -> Vec<(String, IconRequest)> {
        let mut out = Vec::new();
        if self.view != View::Columns {
            return out;
        }
        let mut paths = self.column_paths();
        paths.pop();
        if let Child::Folder(p) = self.child_column() {
            paths.push(p);
        }
        let (h, s) = (self.frame().content.h, self.scale);
        for dir in paths {
            let Some(c) = self.column(&dir) else { continue };
            let sy = c.scroll.round();
            for pos in layout::row_range(sy, sy + h, c.list.len(), s) {
                let Some(e) = c.list.entry(pos) else { continue };
                if let Some((key, size, thumbnail)) = self.icon_key_in(&dir, e) {
                    out.push((key.clone(), IconRequest { key, path: model::join(&dir, &e.name), size, thumbnail }));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::view::{Action, vk};
    use crate::files::strings::FileStrings;
    use crate::Mods;
    use std::rc::Rc;

    fn dir(n: &str) -> Entry {
        Entry::new(n, true, 0, 0, 0)
    }

    fn file(n: &str) -> Entry {
        Entry::new(n, false, 1, 0, 0)
    }

    fn browser() -> Browser {
        let mut b = Browser::new(&FileStrings::EN, Rc::new(crate::files::art::Art::new()), 1000.0, 600.0, 1.0);
        let _ = b.set_view(View::Columns);
        let _ = b.navigate("C:\\a\\b");
        b.loaded(vec![dir("sub"), file("x.txt")], vec![], true, None);
        b
    }

    fn answer(b: &mut Browser) {
        for p in b.column_requests() {
            let entries = match p.as_str() {
                "C:\\" => vec![dir("a")],
                "C:\\a" => vec![dir("b"), file("z")],
                "C:\\a\\b\\sub" => vec![file("deep1"), file("deep2")],
                _ => vec![],
            };
            b.column_loaded(&p, entries, vec![], false);
        }
    }

    #[test]
    fn asks_for_parents_and_the_selected_folder_once() {
        let mut b = browser();
        assert_eq!(b.column_requests(), ["C:\\", "C:\\a"]);
        assert!(b.column_requests().is_empty());
        b.key(vk::DOWN, Mods::default());
        assert_eq!(b.column_requests(), ["C:\\a\\b\\sub"]);
        b.key(vk::DOWN, Mods::default());
        assert_eq!(b.child_column(), Child::Preview);
        assert!(b.column_requests().is_empty());
    }

    #[test]
    fn arrows_walk_the_columns_without_waiting() {
        let mut b = browser();
        b.key(vk::DOWN, Mods::default());
        answer(&mut b);
        let a = b.key(vk::RIGHT, Mods::default());
        assert_eq!(a, Some(vec![Action::Navigate("C:\\a\\b\\sub".into())]));
        // Shown from the cache at once, first item selected.
        assert_eq!(b.selected_paths(), ["C:\\a\\b\\sub\\deep1"]);
        // The real listing replaces the cached one rather than adding to it.
        b.loaded(vec![file("deep1")], vec![], false, None);
        b.loaded(vec![file("deep3")], vec![], true, None);
        assert_eq!(b.list.len(), 2);
        assert_eq!(b.selected_paths(), ["C:\\a\\b\\sub\\deep1"]);
        b.key(vk::LEFT, Mods::default());
        assert_eq!(b.path, "C:\\a\\b");
        assert_eq!(b.selected_paths(), ["C:\\a\\b\\sub"]);
    }

    #[test]
    fn a_click_in_a_parent_column_focuses_it() {
        let mut b = browser();
        answer(&mut b);
        let r = b.column_rect(1);
        let text = crate::text::Text::bundled();
        let (x, y) = (r.x + 40.0, r.y + layout::row_y(1, 1.0) + 5.0);
        assert_eq!(b.hit(x, y, &text), Hit::Column { col: 1, row: Some(1) });
        let out = b.mouse_down(x, y, Mods::default(), false, &text);
        assert_eq!(out, [Action::Navigate("C:\\a".into())]);
        assert_eq!(b.selected_paths(), ["C:\\a\\z"]);
    }

    #[test]
    fn newest_column_scrolls_into_view() {
        let mut b = browser();
        b.resize(700.0, 500.0, 1.0);
        answer(&mut b);
        b.key(vk::DOWN, Mods::default());
        answer(&mut b);
        let c = b.frame().content;
        for _ in 0..60 {
            b.tick(1.0 / 60.0);
        }
        assert!(b.column_rect(3).right() <= c.right() + 0.5);
        b.hwheel(-10_000.0, false);
        assert_eq!(b.column_rect(0).x, c.x);
    }

    #[test]
    fn columns_start_at_the_sidebar_place() {
        let mut b = browser();
        b.sections = vec![crate::files::view::Section { title: "f", places: vec![crate::files::view::Place {
            name: "a".into(), path: "C:\\a".into(), icon: crate::files::art::PlaceIcon::Home, eject: false,
        }] }];
        assert_eq!(b.column_paths(), ["C:\\a", "C:\\a\\b"]);
    }
}
