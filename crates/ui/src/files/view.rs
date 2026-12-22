//! The state machine of one file manager window: navigation, scrolling,
//! selection, the search and rename fields, and what the host must do in
//! response (`Action`). The host feeds input in window pixels.

use std::collections::HashSet;
use std::rc::Rc;

use super::art::{Art, PlaceIcon};
use super::cache::Bounded;
use super::field::{Field, valid_name};
use super::format::Civil;
use super::layout::{self, Columns, Frame, Grid, Rect, View};
use super::model::{self, Column, Entry, History, Listing, Visit};
use super::strings::FileStrings;
use super::undo;
use crate::Mods;
use crate::gfx::Image;
use crate::text::{Text, Weight};

// Windows virtual-key codes the browser understands.
pub mod vk {
    pub const BACK: u32 = 0x08;
    pub const TAB: u32 = 0x09;
    pub const RETURN: u32 = 0x0D;
    pub const ESCAPE: u32 = 0x1B;
    pub const SPACE: u32 = 0x20;
    pub const P: u32 = 0x50;
    pub const PRIOR: u32 = 0x21;
    pub const NEXT: u32 = 0x22;
    pub const END: u32 = 0x23;
    pub const HOME: u32 = 0x24;
    pub const LEFT: u32 = 0x25;
    pub const UP: u32 = 0x26;
    pub const RIGHT: u32 = 0x27;
    pub const DOWN: u32 = 0x28;
    pub const DELETE: u32 = 0x2E;
    pub const KEY_1: u32 = 0x31;
    pub const KEY_2: u32 = 0x32;
    pub const KEY_3: u32 = 0x33;
    pub const A: u32 = 0x41;
    pub const C: u32 = 0x43;
    pub const D: u32 = 0x44;
    pub const F: u32 = 0x46;
    pub const L: u32 = 0x4C;
    pub const N: u32 = 0x4E;
    pub const V: u32 = 0x56;
    pub const W: u32 = 0x57;
    pub const X: u32 = 0x58;
    pub const Z: u32 = 0x5A;
    pub const F2: u32 = 0x71;
    pub const F5: u32 = 0x74;
    pub const OEM_PERIOD: u32 = 0xBE;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub path: String,
    pub icon: PlaceIcon,
    pub eject: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub places: Vec<Place>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Load {
    Loading,
    Done,
    /// A Win32 error code.
    Failed(u32),
}

/// What the host has to do. Paths are full paths.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Start enumerating this folder (cancel any older enumeration).
    Navigate(String),
    /// Open files with their default programs.
    OpenFiles(Vec<String>),
    NewWindow(String),
    /// Not a folder we can list (shell: locations): hand it to the shell.
    ShellOpen(String),
    Rename { path: String, to: String },
    Delete { paths: Vec<String>, permanent: bool },
    Clipboard { paths: Vec<String>, cut: bool },
    Paste { into: String },
    Duplicate(Vec<String>),
    /// Create folder `name` in `dir` and move `paths` into it.
    NewFolderWith { dir: String, name: String, paths: Vec<String> },
    CopyAsPath(Vec<String>),
    /// Reverse one earlier operation of this window.
    Undo(Vec<undo::Step>),
    NewFolder { path: String },
    /// The shell's context menu at window pixel `x, y`; no paths means the
    /// folder background menu.
    ContextMenu { paths: Vec<String>, x: f32, y: f32 },
    DragOut(Vec<String>),
    Eject(String),
    Close,
    Minimize,
    Zoom,
    Refresh,
    /// View options changed; persist them.
    SaveOptions,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    None,
    /// A column of the column view other than the focused one.
    Column { col: usize, row: Option<usize> },
    ViewColumns,
    ScopeFolder,
    ScopeSubfolders,
    /// Empty toolbar or sidebar space: the host reports a caption there.
    Caption,
    Light(usize),
    Back,
    Forward,
    ViewIcons,
    ViewList,
    Preview,
    NewFolder,
    Search,
    SearchClear,
    Place(usize, usize),
    Eject(usize, usize),
    Header(Column),
    Item(usize),
    Blank,
    Scrollbar,
    Crumb(usize),
}

pub enum IconSlot {
    Pending,
    Ready(Rc<Image>),
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IconRequest {
    pub key: String,
    pub path: String,
    pub size: u32,
    pub thumbnail: bool,
}

#[path = "deep.rs"]
pub mod deep;
#[path = "columns.rs"]
pub(super) mod columns;

#[derive(Clone, Debug)]
enum Press {
    /// `narrow`: a plain click inside a multi-selection; it selects just this
    /// item on release, so a drag can still take the whole selection along.
    Item { name: String, x: f32, y: f32, solo: bool, label: bool, narrow: bool },
    /// Rubber band; corners in content coordinates (scroll included).
    Band { x0: f32, y0: f32, x1: f32, y1: f32, base: Vec<String> },
    Button(Hit),
    Scrollbar { grab: f32 },
    Text { rename: bool },
}

struct Rename {
    name: String,
    field: Field,
}

/// Memory held by one window's icons and thumbnails.
const ICON_BUDGET: usize = 64 << 20;

/// Extensions whose icon is the file's own (programs, shortcuts, icons).
const OWN_ICON: &[&str] = &["exe", "lnk", "ico", "url", "msi", "scr", "cur", "ani", "appref-ms", "website"];
/// Extensions with picture thumbnails in icon view.
const THUMBS: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp", "heic", "tif", "tiff", "mp4", "mov", "mkv", "avi", "wmv", "psd", "pdf"];

const DRAG_START: f32 = 5.0;
const TYPE_RESET: f32 = 1.0;
const SLOW_CLICK: f32 = 0.55;
const SCROLLBAR_LINGER: f32 = 1.2;

pub struct Browser {
    pub strings: &'static FileStrings,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub active: bool,
    pub maximized: bool,
    pub path: String,
    pub list: Listing,
    pub view: View,
    pub show_pathbar: bool,
    pub show_preview: bool,
    pub(super) quick_look: bool,
    pub(super) look_phase: f32,
    pub(super) motion: super::motion::Motion,
    pub(super) control_skin: std::cell::RefCell<Vec<super::draw::GlassSkin>>,
    pub(super) preview_layer: std::cell::RefCell<Option<super::draw::PreviewLayer>>,
    pub(super) quick_look_layer: std::cell::RefCell<Option<super::draw::PreviewLayer>>,
    pub(super) image_epoch: u64,
    reduce_motion: bool,
    preview_key: Option<String>,
    preview_fallback: Option<Rc<Image>>,
    preview_pending: bool,
    pub(super) sidebar_cache: std::cell::RefCell<Option<super::draw::SidebarCache>>,
    pub sections: Vec<Section>,
    /// Display names of roots ("C:\" -> "Локальный диск (C:)") for the path bar.
    pub root_names: Vec<(String, String)>,
    history: History,
    pub load: Load,
    pub free: Option<u64>,
    pub(super) scroll: f32,
    target: f32,
    pub(super) scrollbar_t: f32,
    pub(super) hover: Hit,
    pub(super) lights_hover: bool,
    press: Option<Press>,
    pub(super) search: Field,
    pub(super) search_focus: bool,
    rename: Option<Rename>,
    type_buf: String,
    type_at: f32,
    pub(super) time: f32,
    caret_since: f32,
    slow_rename: Option<(String, f32)>,
    /// Press, menu and timer targets are kept by name: a refresh reorders
    /// positions while they are still pending.
    menu_target: Option<String>,
    pub icons: Bounded<IconSlot>,
    visible_keys: HashSet<String>,
    /// A folder item (position) or the current folder (None) under a drag.
    pub drop_hover: Option<Option<usize>>,
    pub now: Civil,
    pub tz: i64,
    pub(super) art: Rc<Art>,
    pub dirty: bool,
    restore: Option<Visit>,
    /// Name to select once listed, and whether to rename it.
    select_when_seen: Option<(String, bool)>,
    /// For a rename: the old name, which must be gone first. A rename that
    /// failed on a name collision must not select the other file.
    select_after_gone: Option<String>,
    pub undo: undo::Stack,
    pub(super) miller: columns::Miller,
    pub(super) deep: deep::Deep,
}

impl Browser {
    pub fn new(strings: &'static FileStrings, art: Rc<Art>, w: f32, h: f32, scale: f32) -> Self {
        let mut list = Listing::default();
        list.kinds.folder = strings.folder.into();
        list.kinds.file = strings.file.into();
        Self {
            strings,
            w,
            h,
            scale,
            active: true,
            maximized: false,
            path: String::new(),
            list,
            view: View::Icons,
            show_pathbar: true,
            show_preview: false,
            quick_look: false,
            look_phase: 0.0,
            motion: super::motion::Motion::default(),
            control_skin: std::cell::RefCell::default(),
            preview_layer: std::cell::RefCell::default(),
            quick_look_layer: std::cell::RefCell::default(),
            image_epoch: 0,
            reduce_motion: false,
            preview_key: None,
            preview_fallback: None,
            preview_pending: false,
            sidebar_cache: std::cell::RefCell::default(),
            sections: Vec::new(),
            root_names: Vec::new(),
            history: History::default(),
            load: Load::Done,
            free: None,
            scroll: 0.0,
            target: 0.0,
            scrollbar_t: 0.0,
            hover: Hit::None,
            lights_hover: false,
            press: None,
            search: Field::default(),
            search_focus: false,
            rename: None,
            type_buf: String::new(),
            type_at: -10.0,
            time: 0.0,
            caret_since: 0.0,
            slow_rename: None,
            menu_target: None,
            icons: Bounded::new(ICON_BUDGET),
            visible_keys: HashSet::new(),
            drop_hover: None,
            now: Civil { year: 2000, month: 1, day: 1, hour: 0, minute: 0 },
            tz: 0,
            art,
            dirty: true,
            restore: None,
            select_when_seen: None,
            select_after_gone: None,
            undo: undo::Stack::default(),
            miller: columns::Miller::default(),
            deep: deep::Deep::default(),
        }
    }

    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
        if reduce {
            self.finish_motion();
        }
    }

    pub fn finish_motion(&mut self) {
        self.scroll = self.target;
        self.miller.scroll = self.miller.target;
        self.motion.finish();
        self.look_phase = if self.quick_look { 1.0 } else { 0.0 };
        self.dirty = true;
    }

    fn set_quick_look(&mut self, visible: bool) {
        self.slow_rename = None;
        self.press = None;
        self.quick_look = visible;
        if self.reduce_motion || self.frame().quick_look_layer().is_none() {
            self.look_phase = if visible { 1.0 } else { 0.0 };
        }
        self.dirty = true;
    }

    fn look_moving(&self) -> bool {
        if self.quick_look { self.look_phase < 1.0 } else { self.look_phase > 0.0 }
    }

    pub fn frame(&self) -> Frame {
        layout::frame(self.w, self.h, self.scale, self.view, self.show_pathbar)
            .with_scope(self.scope_shown())
            .with_preview(self.show_preview)
    }

    pub fn resize(&mut self, w: f32, h: f32, scale: f32) {
        if (w, h, scale) != (self.w, self.h, self.scale) {
            let rescale = scale / self.scale;
            self.w = w;
            self.h = h;
            self.scale = scale;
            self.scroll *= rescale;
            self.target *= rescale;
            self.clamp_scroll();
            if self.look_moving() && self.frame().quick_look_layer().is_none() {
                self.look_phase = f32::from(self.quick_look);
            }
            self.dirty = true;
        }
    }

    /// The window title: a sidebar place's name ("Загрузки" rather than the
    /// folder's on-disk "Downloads"), a drive's label, else the folder name.
    pub fn title(&self) -> &str {
        self.root_name(&self.path).unwrap_or_else(|| model::leaf(&self.path))
    }

    fn root_name(&self, path: &str) -> Option<&str> {
        self.sections
            .iter()
            .flat_map(|s| &s.places)
            .find(|p| model::same_path(&p.path, path))
            .map(|p| p.name.as_str())
            .or_else(|| self.root_names.iter().find(|(p, _)| model::same_path(p, path)).map(|(_, n)| n.as_str()))
    }

    pub fn can_back(&self) -> bool {
        self.history.can_back()
    }

    pub fn can_forward(&self) -> bool {
        self.history.can_forward()
    }

    pub fn renaming(&self) -> Option<(&str, &Field)> {
        self.rename.as_ref().map(|r| (r.name.as_str(), &r.field))
    }

    pub fn band(&self) -> Option<Rect> {
        match &self.press {
            Some(Press::Band { x0, y0, x1, y1, .. }) => Some(Rect::span(*x0, *y0, *x1, *y1)),
            _ => None,
        }
    }

    /// What the pointer is over (for the host's cursor shape).
    pub fn hover(&self) -> Hit {
        self.hover
    }

    /// After `navigate`: select `name` once the listing has it (an
    /// "open folder and select" request).
    pub fn select_when_listed(&mut self, name: &str) {
        self.select_after_gone = None;
        self.select_when_seen = Some((name.to_string(), false));
    }

    /// The context-menu key: the menu of the selection, at its item, or of
    /// the folder background.
    pub fn menu_key(&mut self) -> Vec<Action> {
        if self.quick_look {
            return Vec::new();
        }
        let f = self.frame();
        let s = self.scale;
        let paths = self.selected_paths();
        let pos = self.list.cursor.filter(|&c| self.list.is_selected(c)).or_else(|| self.list.selected_positions().first().copied());
        let (x, y) = match pos {
            Some(p) if !paths.is_empty() => {
                self.ensure_visible(p);
                self.scroll = self.target;
                let sy = self.scroll_y();
                match self.view {
                    View::Icons => {
                        let t = Grid::new(f.content.w, s).tile(p);
                        (f.content.x + t.x + t.w / 2.0, f.content.y + t.bottom() - sy)
                    }
                    View::List | View::Columns => (self.list_rect().x + 80.0 * s, f.content.y + layout::row_y(p, s) - sy + layout::ROW_H * s),
                }
            }
            _ => (f.content.x + f.content.w / 2.0, f.content.y + f.content.h / 3.0),
        };
        self.menu_target = pos.and_then(|p| self.list.entry(p)).map(|e| e.name.clone());
        self.select_when_seen = None;
        vec![Action::ContextMenu { paths, x, y }]
    }

    /// Rename chosen in the context menu: the item that was clicked, not the
    /// first of the selection. Sidebar places have no target.
    pub fn rename_menu_target(&mut self) {
        if let Some(p) = self.menu_target.take().and_then(|n| self.list.position_of(&n)) {
            self.begin_rename(p);
        }
    }

    /// Quick Look chosen in the context menu.
    pub fn show_quick_look(&mut self) {
        if self.preview_entry().is_some() {
            self.set_quick_look(true);
        }
    }

    /// Whether the open context menu belongs to an item of this folder.
    pub fn menu_on_item(&self) -> bool {
        self.menu_target.is_some()
    }

    /// A file operation failed or was cancelled: nothing new will appear.
    pub fn forget_pending_select(&mut self) {
        self.select_when_seen = None;
    }

    pub fn caret_on(&self) -> bool {
        ((self.time - self.caret_since) / 0.53) as i64 % 2 == 0
    }

    // -- navigation -------------------------------------------------------

    fn visit(&self) -> Visit {
        Visit {
            path: self.path.clone(),
            scroll: self.scroll,
            selected: self.list.cursor.and_then(|c| self.list.entry(c)).map(|e| e.name.clone()),
        }
    }

    /// Opens `path` in this window.
    pub fn navigate(&mut self, path: &str) -> Vec<Action> {
        if path.starts_with("shell:") {
            return vec![Action::ShellOpen(path.into())];
        }
        if !self.path.is_empty() && model::same_path(path, &self.path) {
            return vec![Action::Refresh];
        }
        if !self.path.is_empty() {
            self.history.visit(self.visit());
        }
        self.enter(path, None)
    }

    pub(super) fn active_place_y(&self, path: &str) -> Option<f32> {
        if path.is_empty() {
            return None;
        }
        self.sidebar_rows().into_iter().find_map(|(si, pi, y)| {
            model::same_path(&self.sections[si].places[pi].path, path).then_some(y)
        })
    }

    fn enter(&mut self, path: &str, restore: Option<Visit>) -> Vec<Action> {
        let from = self.active_place_y(&self.path).map(|y| y / self.scale);
        let to = self.active_place_y(path).map(|y| y / self.scale);
        self.motion.navigate(from, to, !self.reduce_motion && !self.path.is_empty());
        // Coming up out of a folder selects it, as Finder does.
        let from_child = model::parent(&self.path).is_some_and(|p| model::same_path(&p, path));
        let child_name = from_child.then(|| model::leaf(&self.path).to_string());
        self.quick_look = false;
        self.look_phase = 0.0;
        self.leave_column();
        // Leaving search results goes back to the column view they replaced.
        if std::mem::take(&mut self.deep).columns && self.view == View::List {
            self.view = View::Columns;
        }
        self.path = path.to_string();
        self.list.clear();
        self.load = Load::Loading;
        self.free = None;
        self.scroll = 0.0;
        self.target = 0.0;
        self.search = Field::default();
        self.search_focus = false;
        self.rename = None;
        self.press = None;
        self.slow_rename = None;
        self.menu_target = None;
        self.restore = restore;
        self.select_after_gone = None;
        self.select_when_seen = child_name.map(|n| (n, false));
        self.seed_column();
        self.apply_pending_select();
        self.dirty = true;
        vec![Action::Navigate(path.to_string())]
    }

    pub fn back(&mut self) -> Vec<Action> {
        let cur = self.visit();
        match self.history.back(cur) {
            Some(v) => {
                let p = v.path.clone();
                self.enter(&p, Some(v))
            }
            None => Vec::new(),
        }
    }

    pub fn forward(&mut self) -> Vec<Action> {
        let cur = self.visit();
        match self.history.forward(cur) {
            Some(v) => {
                let p = v.path.clone();
                self.enter(&p, Some(v))
            }
            None => Vec::new(),
        }
    }

    pub fn up(&mut self) -> Vec<Action> {
        match model::parent(&self.path) {
            Some(p) => self.navigate(&p),
            None => Vec::new(),
        }
    }

    /// A batch of entries arrived; `done` ends the enumeration.
    pub fn loaded(&mut self, entries: Vec<Entry>, kinds: Vec<(String, String)>, done: bool, free: Option<u64>) {
        self.list.kinds.map.extend(kinds);
        let entries = self.collect_seeded(entries, done);
        if !entries.is_empty() {
            self.list.extend(entries);
            if std::mem::take(&mut self.motion.reveal_next_listing) {
                self.motion.show_contents(!self.reduce_motion);
            }
        }
        if free.is_some() {
            self.free = free;
        }
        if done {
            self.load = Load::Done;
            self.motion.reveal_next_listing = false;
            if let Some(v) = self.restore.take() {
                self.target = v.scroll;
                self.scroll = v.scroll;
                self.clamp_scroll();
                if let Some(p) = v.selected.and_then(|n| self.list.position_of(&n)) {
                    self.list.select_only(p);
                }
            }
        }
        self.apply_pending_select();
        self.apply_select_first();
        self.dirty = true;
    }

    /// A live refresh: the whole folder again, selection kept by name.
    pub fn replaced(&mut self, entries: Vec<Entry>, kinds: Vec<(String, String)>, free: Option<u64>) {
        // A folder refresh must not overwrite search results.
        if self.searching_deep() {
            return;
        }
        self.list.kinds.map.extend(kinds);
        self.list.set_entries(entries);
        if free.is_some() {
            self.free = free;
        }
        self.load = Load::Done;
        if let Some(r) = &self.rename
            && self.list.position_of(&r.name).is_none()
        {
            self.rename = None;
        }
        self.stale_columns();
        self.drop_stale_targets();
        self.apply_pending_select();
        self.clamp_scroll();
        self.dirty = true;
    }

    /// Cancels a press or a slow-click rename whose item is gone.
    fn drop_stale_targets(&mut self) {
        let gone = |n: &str| self.list.position_of(n).is_none();
        if matches!(&self.press, Some(Press::Item { name, .. }) if gone(name)) {
            self.press = None;
        }
        if self.slow_rename.as_ref().is_some_and(|(n, _)| gone(n)) {
            self.slow_rename = None;
        }
    }

    pub fn failed(&mut self, code: u32) {
        self.load = Load::Failed(code);
        self.dirty = true;
    }

    fn apply_pending_select(&mut self) {
        let Some((name, rename)) = self.select_when_seen.clone() else { return };
        if self.select_after_gone.as_deref().is_some_and(|old| self.list.position_of(old).is_some()) {
            return;
        }
        if let Some(p) = self.list.position_of(&name) {
            self.select_when_seen = None;
            self.list.select_only(p);
            self.ensure_visible(p);
            if rename {
                self.begin_rename(p);
            }
        }
    }

    pub fn set_view(&mut self, v: View) -> Vec<Action> {
        // Choosing columns leaves a search with subfolders.
        if v == View::Columns && self.searching_deep() {
            self.deep.wanted = false;
        }
        self.deep.columns = false;
        if self.view == v {
            return Vec::new();
        }
        self.motion.layout(self.view, v, !self.reduce_motion && !self.list.is_empty());
        self.view = v;
        self.rename = None;
        self.scroll = 0.0;
        self.target = 0.0;
        if let Some(c) = self.list.cursor {
            self.ensure_visible(c);
            self.scroll = self.target;
        }
        self.dirty = true;
        vec![Action::SaveOptions]
    }

    pub fn toggle_hidden(&mut self) -> Vec<Action> {
        let on = !self.list.show_hidden;
        self.list.set_show_hidden(on);
        // The walk decides what hidden folders it enters.
        self.search_again();
        self.clamp_scroll();
        self.dirty = true;
        vec![Action::SaveOptions]
    }

    pub fn toggle_preview(&mut self) -> Vec<Action> {
        let was_visible = self.frame().preview.w > 0.0;
        self.show_preview = !self.show_preview;
        let is_visible = self.frame().preview.w > 0.0;
        self.motion.set_inspector(is_visible, !self.reduce_motion && was_visible != is_visible);
        self.slow_rename = None;
        self.clamp_scroll();
        if let Some(pos) = self.list.cursor.filter(|&c| self.list.is_selected(c)) {
            self.ensure_visible(pos);
            self.scroll = self.target;
        }
        self.dirty = true;
        vec![Action::SaveOptions]
    }

    pub(super) fn preview_entry(&self) -> Option<&Entry> {
        if self.list.selected_count() != 1 {
            return None;
        }
        self.list.cursor.filter(|&p| self.list.is_selected(p))
            .and_then(|p| self.list.entry(p))
            .or_else(|| self.list.selected_entries().next())
    }

    pub fn toggle_pathbar(&mut self) -> Vec<Action> {
        self.show_pathbar = !self.show_pathbar;
        self.clamp_scroll();
        self.dirty = true;
        vec![Action::SaveOptions]
    }

    pub fn sort_by(&mut self, c: Column) -> Vec<Action> {
        let s = self.list.sort.clicked(c);
        self.list.set_sort(s);
        self.dirty = true;
        vec![Action::SaveOptions]
    }

    // -- paths ------------------------------------------------------------

    fn path_of(&self, e: &Entry) -> String {
        model::join(&self.path, &e.name)
    }

    pub fn selected_paths(&self) -> Vec<String> {
        self.list.selected_entries().map(|e| self.path_of(e)).collect()
    }

    pub fn crumbs(&self) -> Vec<(String, String)> {
        model::crumbs(&self.path)
            .into_iter()
            .map(|(p, n)| {
                let n = self.root_name(&p).map(str::to_string).unwrap_or(n);
                (p, n)
            })
            .collect()
    }

    /// A name for a new folder that is not taken: «Новая папка», «Новая папка (2)».
    pub fn new_folder_name(&self) -> String {
        self.free_name(self.strings.new_folder_name)
    }

    fn free_name(&self, base: &str) -> String {
        let taken = |n: &str| self.list.entries.iter().any(|e| e.lower == n.to_lowercase());
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} ({i})")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
    }

    pub fn new_folder(&mut self) -> Vec<Action> {
        if self.load != Load::Done || self.searching_deep() {
            return Vec::new();
        }
        let name = self.new_folder_name();
        self.select_after_gone = None;
        self.select_when_seen = Some((name.clone(), true));
        vec![Action::NewFolder { path: self.path_of(&Entry::new(name, true, 0, 0, 0)) }]
    }

    pub fn duplicate(&mut self) -> Vec<Action> {
        let paths = self.selected_paths();
        if paths.is_empty() || self.load != Load::Done {
            return Vec::new();
        }
        vec![Action::Duplicate(paths)]
    }

    pub fn new_folder_with_selection(&mut self) -> Vec<Action> {
        let paths = self.selected_paths();
        if paths.is_empty() || self.load != Load::Done || self.searching_deep() {
            return Vec::new();
        }
        let name = self.free_name(self.strings.new_folder_with_items);
        self.select_after_gone = None;
        self.select_when_seen = Some((name.clone(), true));
        vec![Action::NewFolderWith { dir: self.path.clone(), name, paths }]
    }

    pub fn copy_as_path(&self) -> Vec<Action> {
        let paths = self.selected_paths();
        if paths.is_empty() { Vec::new() } else { vec![Action::CopyAsPath(paths)] }
    }

    pub fn undo_last(&mut self) -> Vec<Action> {
        self.undo.pop().map(Action::Undo).into_iter().collect()
    }

    /// Opens the selection: one folder in place, files with their programs,
    /// several folders in new windows.
    pub fn open_selection(&mut self, new_window: bool) -> Vec<Action> {
        let sel: Vec<Entry> = self.list.selected_entries().cloned().collect();
        if sel.len() == 1 && sel[0].dir && !new_window {
            let p = self.path_of(&sel[0]);
            return self.navigate(&p);
        }
        let mut out = Vec::new();
        let files: Vec<String> = sel.iter().filter(|e| !e.dir).map(|e| self.path_of(e)).collect();
        if !files.is_empty() {
            out.push(Action::OpenFiles(files));
        }
        for e in sel.iter().filter(|e| e.dir).take(8) {
            out.push(Action::NewWindow(self.path_of(e)));
        }
        out
    }

    // -- scrolling --------------------------------------------------------

    pub fn content_height(&self) -> f32 {
        let f = self.frame();
        match self.view {
            View::Icons => Grid::new(f.content.w, self.scale).height(self.list.len()),
            View::List | View::Columns => layout::list_height(self.list.len(), self.scale),
        }
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - self.frame().content.h).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        let m = self.max_scroll();
        self.target = self.target.clamp(0.0, m);
        self.scroll = self.scroll.clamp(0.0, m);
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll.round()
    }

    /// Wheel input in pixels (positive scrolls down). Notches animate;
    /// touchpad deltas apply at once so the content follows the fingers.
    pub fn wheel(&mut self, dy: f32, smooth: bool) {
        if self.quick_look {
            return;
        }
        if self.view == View::Columns
            && let Hit::Column { col, .. } = self.hover
        {
            self.wheel_column(col, dy);
            return;
        }
        let smooth = smooth && !self.reduce_motion;
        let origin = if smooth { self.target } else { self.scroll };
        self.target = (origin + dy).clamp(0.0, self.max_scroll());
        if !smooth {
            self.scroll = self.target;
        }
        self.scrollbar_t = SCROLLBAR_LINGER;
        self.slow_rename = None;
        self.dirty = true;
    }

    /// Scrolls the least amount that shows item `pos` whole.
    pub fn ensure_visible(&mut self, pos: usize) {
        let f = self.frame();
        let (top, bottom) = match self.view {
            View::Icons => {
                let g = Grid::new(f.content.w, self.scale);
                let c = g.cell(pos);
                (c.y - g.pad.min(c.y), c.bottom())
            }
            View::List | View::Columns => {
                let y = layout::row_y(pos, self.scale);
                (y - layout::LIST_PAD * self.scale, y + layout::ROW_H * self.scale + layout::LIST_PAD * self.scale)
            }
        };
        if top < self.target {
            self.target = top;
        } else if bottom > self.target + f.content.h {
            self.target = bottom - f.content.h;
        }
        self.clamp_scroll();
        if self.reduce_motion {
            self.scroll = self.target;
        }
        self.dirty = true;
    }

    /// Thumb of the overlay scrollbar in window pixels, when there is one.
    pub fn scrollbar(&self) -> Option<Rect> {
        let f = self.frame();
        let total = self.content_height();
        if total <= f.content.h + 0.5 || f.content.h <= 0.0 {
            return None;
        }
        let s = self.scale;
        let inset = 3.0 * s;
        let track = f.content.h - 2.0 * inset;
        let h = (track * f.content.h / total).max(24.0 * s).min(track);
        let y = f.content.y + inset + (track - h) * (self.scroll / (total - f.content.h)).clamp(0.0, 1.0);
        let wide = matches!(self.hover, Hit::Scrollbar) || matches!(self.press, Some(Press::Scrollbar { .. }));
        let w = if wide { layout::SCROLLBAR_WIDE } else { layout::SCROLLBAR_W } * s;
        Some(Rect::new(self.list_rect().right() - w - 3.0 * s, y, w, h))
    }

    pub fn scrollbar_alpha(&self) -> f32 {
        if matches!(self.hover, Hit::Scrollbar) || matches!(self.press, Some(Press::Scrollbar { .. })) {
            return 1.0;
        }
        (self.scrollbar_t / 0.3).clamp(0.0, 1.0)
    }

    // -- time -------------------------------------------------------------

    pub fn needs_quick_look_prepaint(&self) -> bool {
        self.quick_look && self.look_phase == 0.0 && self.quick_look_layer.borrow().is_none()
    }

    /// Visible motion uses the same fast clock: the old timer omitted
    /// sidebar, view, content and inspector tweens and sampled all of
    /// those at 80 ms (about two frames for a whole transition).
    pub fn frame_motion(&self) -> bool {
        self.motion.animating() || self.look_moving() || self.scroll != self.target || self.miller.scroll != self.miller.target
            || (0.0 < self.scrollbar_t && self.scrollbar_t <= 0.38)
            || matches!(self.press, Some(Press::Band { .. }))
    }

    /// Trace label only; no paths, names or selected content.
    pub fn frame_kind(&self) -> &'static str {
        if self.look_moving() { "quick-look" }
        else if self.motion.inspector_moving() { "inspector" }
        else if !self.motion.segment.settled() { "view" }
        else if !self.motion.sidebar.settled() || !self.motion.contents.settled() { "navigation" }
        else if !self.motion.media.settled() { "thumbnail" }
        else { "scroll" }
    }

    pub fn animating(&self) -> bool {
        self.frame_motion() || self.scrollbar_t > 0.0 || self.search_focus
            || self.rename.is_some() || self.slow_rename.is_some()
    }

    /// Slow clock for the caret and scrollbar hold; on Win32 this is
    /// also the fallback if a waitable frame timer is unavailable.
    pub fn timer_ms(&self) -> u32 {
        if self.frame_motion() {
            return 15;
        }
        if !self.animating() {
            return 0;
        }
        let mut wait: f32 = 0.08;
        if let Some(&(_, at)) = self.slow_rename.as_ref() {
            wait = wait.min(at - self.time);
        }
        if self.search_focus || self.rename.is_some() {
            wait = wait.min(0.53 - (self.time - self.caret_since).rem_euclid(0.53));
        }
        (wait * 1000.0).ceil().clamp(15.0, 80.0) as u32
    }

    /// Advances animations by `dt` seconds.
    pub fn tick(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.clamp(0.0, 1.0) } else { 0.0 };
        self.time += dt;
        if self.motion.animating() {
            self.motion.step(dt);
            self.dirty = true;
        }
        if self.look_moving() {
            let duration = if self.quick_look { 0.16 } else { -0.12 };
            self.look_phase = (self.look_phase + dt / duration).clamp(0.0, 1.0);
            self.dirty = true;
        }
        if self.scroll != self.target {
            let prev = self.scroll_y();
            // The same distance in the same time at every refresh rate.
            let k = 1.0 - (-dt * 22.0).exp();
            self.scroll += (self.target - self.scroll) * k;
            if (self.target - self.scroll).abs() <= 0.5 {
                self.scroll = self.target;
            }
            self.dirty |= prev != self.scroll_y();
        }
        if self.miller.scroll != self.miller.target {
            let k = 1.0 - (-dt * 22.0).exp();
            self.miller.scroll += (self.miller.target - self.miller.scroll) * k;
            if (self.miller.target - self.miller.scroll).abs() <= 0.5 {
                self.miller.scroll = self.miller.target;
            }
            self.dirty = true;
        }
        if self.scrollbar_t > 0.0 {
            let before = self.scrollbar_alpha();
            self.scrollbar_t = (self.scrollbar_t - dt).max(0.0);
            self.dirty |= before != self.scrollbar_alpha();
        }
        if self.search_focus || self.rename.is_some() {
            // Only the caret blinks; redraw on its phase changes.
            let before = ((self.time - dt - self.caret_since) / 0.53) as i64;
            let after = ((self.time - self.caret_since) / 0.53) as i64;
            if before != after {
                self.dirty = true;
            }
        }
        if let Some((name, at)) = &self.slow_rename
            && self.time >= *at
        {
            let pos = self.list.position_of(name);
            self.slow_rename = None;
            if let Some(pos) = pos && self.list.selected_count() == 1 && self.list.is_selected(pos) {
                self.begin_rename(pos);
            }
        }
        if let Some(Press::Band { .. }) = &self.press {
            self.autoscroll_band(dt.min(0.05));
        }
    }

    fn autoscroll_band(&mut self, dt: f32) {
        let f = self.frame();
        let Some(Press::Band { y1, .. }) = &self.press else { return };
        let py = *y1 - self.scroll + f.content.y;
        let edge = 24.0 * self.scale;
        let v = if py < f.content.y + edge {
            -(f.content.y + edge - py)
        } else if py > f.content.bottom() - edge {
            py - (f.content.bottom() - edge)
        } else {
            0.0
        };
        if v != 0.0 {
            let d = v * 12.0 * dt;
            let before = self.scroll;
            self.target = (self.target + d).clamp(0.0, self.max_scroll());
            self.scroll = self.target;
            let moved = self.scroll - before;
            if let Some(Press::Band { y1, .. }) = &mut self.press {
                *y1 += moved;
            }
            self.update_band();
        }
    }

    // -- hit testing ------------------------------------------------------

    fn label_size(&self, pos: usize, grid: &Grid, text: &Text) -> (f32, f32) {
        let Some(e) = self.list.entry(pos) else { return (0.0, 0.0) };
        let s = self.scale;
        let max_w = grid.pitch_x - 8.0 * s;
        let full = text.measure(&e.name, layout::LABEL_FONT * s, Weight::Regular);
        let w = full.min(max_w) + 8.0 * s;
        let lines = if full > max_w { 2.0 } else { 1.0 };
        (w, lines * layout::LABEL_LINE * s)
    }

    /// What is under window pixel `x, y`.
    pub fn hit(&self, x: f32, y: f32, text: &Text) -> Hit {
        if self.quick_look {
            // Do not let pointer or native drag/drop hit items under the sheet.
            return Hit::None;
        }
        let f = self.frame();
        let s = self.scale;
        for i in 0..3 {
            let r = f.light(i);
            let pad = 3.0 * s;
            if Rect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, r.h + 2.0 * pad).contains(x, y) {
                return Hit::Light(i);
            }
        }
        if f.sidebar.contains(x, y) {
            return self.hit_sidebar(x, y);
        }
        if x < f.sidebar.right() {
            return Hit::Caption;
        }
        if f.toolbar.contains(x, y) {
            if f.nav.contains(x, y) {
                return if x < f.nav.x + f.nav.w / 2.0 { Hit::Back } else { Hit::Forward };
            }
            if f.view_seg.contains(x, y) {
                let seg = ((x - f.view_seg.x) / (f.view_seg.w / 3.0)) as usize;
                return [Hit::ViewIcons, Hit::ViewList, Hit::ViewColumns][seg.min(2)];
            }
            if f.preview_button.contains(x, y) {
                return Hit::Preview;
            }
            if f.new_folder.contains(x, y) {
                return Hit::NewFolder;
            }
            if f.search.contains(x, y) {
                let clear = !self.search.is_empty() && x > f.search.right() - f.search.h;
                return if clear { Hit::SearchClear } else { Hit::Search };
            }
            return Hit::Caption;
        }
        if f.scope.contains(x, y) {
            return match layout::scope_buttons(f.scope, s).iter().position(|r| r.contains(x, y)) {
                Some(0) => Hit::ScopeFolder,
                Some(_) => Hit::ScopeSubfolders,
                None => Hit::None,
            };
        }
        if f.header.h > 0.0 && f.header.contains(x, y) {
            return Columns::new(f.content.w, s).at(x - f.content.x).map(Hit::Header).unwrap_or(Hit::Blank);
        }
        if f.pathbar.h > 0.0 && f.pathbar.contains(x, y) {
            return self.hit_crumb(x, text).map(Hit::Crumb).unwrap_or(Hit::None);
        }
        if f.status.contains(x, y) {
            return Hit::None;
        }
        if f.content.contains(x, y) {
            if self.view == View::Columns {
                return self.column_hit(x, y);
            }
            if let Some(t) = self.scrollbar()
                && x >= t.x - 4.0 * s
            {
                return Hit::Scrollbar;
            }
            let (cx, cy) = (x - f.content.x, y - f.content.y + self.scroll_y());
            let n = self.list.len();
            let hit = match self.view {
                View::Icons => {
                    let g = Grid::new(f.content.w, s);
                    g.hit(cx, cy, n, |i| self.label_size(i, &g, text))
                }
                View::List | View::Columns => layout::row_at(cy, n, s),
            };
            return hit.map(Hit::Item).unwrap_or(Hit::Blank);
        }
        Hit::None
    }

    /// Sidebar rows: (section, index, row center y).
    pub fn sidebar_rows(&self) -> Vec<(usize, usize, f32)> {
        let s = self.scale;
        let f = self.frame();
        let mut out = Vec::new();
        let mut y = f.sidebar.y + (layout::SB_HEADER_CY - layout::INSET) * s;
        for (si, sec) in self.sections.iter().enumerate() {
            if si > 0 {
                y += layout::SB_ROW_TO_HEADER * s;
            }
            let mut ry = y + layout::SB_HEADER_TO_ROW * s;
            for pi in 0..sec.places.len() {
                out.push((si, pi, ry));
                y = ry;
                ry += layout::SB_ROW_H * s;
            }
        }
        out
    }

    /// Header center y of each sidebar section.
    pub fn section_headers(&self) -> Vec<f32> {
        let s = self.scale;
        let f = self.frame();
        let mut out = Vec::new();
        let mut y = f.sidebar.y + (layout::SB_HEADER_CY - layout::INSET) * s;
        for (si, sec) in self.sections.iter().enumerate() {
            if si > 0 {
                y += layout::SB_ROW_TO_HEADER * s;
            }
            out.push(y);
            if !sec.places.is_empty() {
                y += layout::SB_HEADER_TO_ROW * s + (sec.places.len() - 1) as f32 * layout::SB_ROW_H * s;
            }
        }
        out
    }

    fn hit_sidebar(&self, x: f32, y: f32) -> Hit {
        let s = self.scale;
        let f = self.frame();
        for (si, pi, cy) in self.sidebar_rows() {
            if (y - cy).abs() < layout::SB_ROW_H * s / 2.0 {
                let place = &self.sections[si].places[pi];
                if place.eject && x > f.sidebar.right() - 34.0 * s {
                    return Hit::Eject(si, pi);
                }
                return Hit::Place(si, pi);
            }
        }
        Hit::Caption
    }

    /// Path bar items as (x, width) in window pixels.
    pub fn crumb_boxes(&self, text: &Text) -> Vec<(f32, f32)> {
        let f = self.frame();
        let s = self.scale;
        let mut x = f.pathbar.x + 12.0 * s;
        let mut out = Vec::new();
        for (_, name) in self.crumbs() {
            let w = (layout::STATUS_FONT + 4.0) * s + text.measure(&name, layout::STATUS_FONT * s, Weight::Regular).min(220.0 * s);
            out.push((x, w));
            x += w + 18.0 * s;
        }
        // Too long for the bar: the front of the path slides out on the left.
        let over = x - f.pathbar.right();
        if over > 0.0 {
            for b in &mut out {
                b.0 -= over;
            }
        }
        out
    }

    fn hit_crumb(&self, x: f32, text: &Text) -> Option<usize> {
        self.crumb_boxes(text).iter().position(|(cx, w)| x >= *cx && x < cx + w)
    }

    // -- mouse ------------------------------------------------------------

    pub fn mouse_move(&mut self, x: f32, y: f32, text: &Text) -> Vec<Action> {
        let f = self.frame();
        let lit = !self.quick_look && f.lights().contains(x, y);
        if lit != self.lights_hover {
            self.lights_hover = lit;
            self.dirty = true;
        }
        let h = self.hit(x, y, text);
        if h != self.hover {
            // Moving across rows is not a visual change; the interaction
            // model still receives the exact hit for selection and dragging.
            let paints = |hit| matches!(hit, Hit::Back | Hit::Forward | Hit::ViewIcons | Hit::ViewList | Hit::ViewColumns | Hit::Preview
                | Hit::NewFolder | Hit::Place(..) | Hit::Eject(..) | Hit::Crumb(_) | Hit::Scrollbar);
            self.dirty |= paints(h) || paints(self.hover);
            self.hover = h;
        }
        let s = self.scale;
        match self.press.clone() {
            Some(Press::Item { name, x: px, y: py, .. }) => {
                if (x - px).hypot(y - py) > DRAG_START * s {
                    self.press = None;
                    self.slow_rename = None;
                    let Some(pos) = self.list.position_of(&name) else { return Vec::new() };
                    if !self.list.is_selected(pos) {
                        self.list.select_only(pos);
                    }
                    let paths = self.selected_paths();
                    self.dirty = true;
                    if !paths.is_empty() {
                        return vec![Action::DragOut(paths)];
                    }
                }
            }
            Some(Press::Band { .. }) => {
                if let Some(Press::Band { x1, y1, .. }) = &mut self.press {
                    *x1 = (x - f.content.x).clamp(0.0, f.content.w);
                    *y1 = y - f.content.y + self.scroll;
                }
                self.update_band();
            }
            Some(Press::Scrollbar { grab }) => {
                if let Some(t) = self.scrollbar() {
                    let inset = 3.0 * s;
                    let track = f.content.h - 2.0 * inset - t.h;
                    if track > 0.0 {
                        let k = ((y - grab - f.content.y - inset) / track).clamp(0.0, 1.0);
                        self.target = k * self.max_scroll();
                        self.scroll = self.target;
                        self.scrollbar_t = SCROLLBAR_LINGER;
                        self.dirty = true;
                    }
                }
            }
            Some(Press::Text { rename }) => {
                let fx = self.field_x(rename);
                let fs = if rename { self.rename_font() } else { layout::SEARCH_FONT * s };
                let field = if rename { self.rename.as_mut().map(|r| &mut r.field) } else { Some(&mut self.search) };
                if let (Some(field), Some(fx)) = (field, fx) {
                    let i = field.index_at(x - fx, |t| text.measure(t, fs, Weight::Regular));
                    field.caret = i;
                    self.dirty = true;
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn update_band(&mut self) {
        let f = self.frame();
        let Some(Press::Band { x0, y0, x1, y1, base }) = &self.press else { return };
        let band = Rect::span(*x0, *y0, *x1, *y1);
        let n = self.list.len();
        let inside: Vec<usize> = match self.view {
            View::Icons => Grid::new(f.content.w, self.scale).in_band(&band, n),
            // Columns start no band.
            View::Columns => return,
            View::List => {
                let cols = Columns::new(f.content.w, self.scale);
                let name = cols.cols[0];
                if band.x > name.1 + name.2 {
                    Vec::new()
                } else {
                    layout::row_range(band.y, band.bottom(), n, self.scale).collect()
                }
            }
        };
        let base: Vec<usize> = base.iter().filter_map(|n| self.list.position_of(n)).collect();
        self.list.band(&base, &inside);
        self.dirty = true;
    }

    pub fn mouse_leave(&mut self) {
        if self.hover != Hit::None || self.lights_hover {
            self.hover = Hit::None;
            self.lights_hover = false;
            self.dirty = true;
        }
    }

    /// Left button down. `double` is the second click of a double-click.
    pub fn mouse_down(&mut self, x: f32, y: f32, mods: Mods, double: bool, text: &Text) -> Vec<Action> {
        let out = self.press_at(x, y, mods, double, text);
        // The click decides what is selected now; a late refresh must not
        // move the selection back to a file this click renamed or created.
        self.select_when_seen = None;
        out
    }

    fn press_at(&mut self, x: f32, y: f32, mods: Mods, double: bool, text: &Text) -> Vec<Action> {
        if self.quick_look {
            let sheet = self.frame().quick_look();
            if !sheet.contains(x, y) || sheet_close(sheet, self.scale).contains(x, y) {
                self.set_quick_look(false);
            }
            return Vec::new();
        }
        let mut out = Vec::new();
        let hit = self.hit(x, y, text);
        self.hover = hit;
        self.dirty = true;
        let in_field = |h: Hit| matches!(h, Hit::Search | Hit::SearchClear);
        // A click anywhere else commits the rename (Finder does the same).
        if self.rename.is_some() && !self.rename_box_contains(x, y, text) {
            out.extend(self.commit_rename());
        } else if self.rename.is_some() {
            let fs = self.rename_font();
            if let Some(fx) = self.field_x(true)
                && let Some(r) = self.rename.as_mut()
            {
                let i = r.field.index_at(x - fx, |t| text.measure(t, fs, Weight::Regular));
                if double {
                    r.field.select_all();
                } else {
                    r.field.select(if mods.shift { r.field.anchor } else { i }, i);
                }
                self.press = Some(Press::Text { rename: true });
            }
            return out;
        }
        if !in_field(hit) && self.search_focus {
            self.search_focus = false;
        }
        self.slow_rename = None;
        match hit {
            Hit::Item(pos) => {
                let solo = self.list.selected_count() == 1 && self.list.is_selected(pos);
                if double {
                    if !self.list.is_selected(pos) {
                        self.list.select_only(pos);
                        // The first click may have shifted the columns: open
                        // only what it selected.
                        if self.view == View::Columns {
                            return out;
                        }
                    }
                    out.extend(self.open_selection(mods.ctrl));
                    self.press = None;
                    return out;
                }
                let mut narrow = false;
                if mods.ctrl || mods.shift {
                    self.list.click(pos, mods.ctrl, mods.shift);
                } else if !self.list.is_selected(pos) {
                    self.list.select_only(pos);
                } else {
                    narrow = self.list.selected_count() > 1;
                }
                let label = self.on_label(pos, x, y, text);
                let Some(name) = self.list.entry(pos).map(|e| e.name.clone()) else { return out };
                self.press = Some(Press::Item { name, x, y, solo, label, narrow });
            }
            Hit::Blank => {
                let f = self.frame();
                let (cx, cy) = (x - f.content.x, y - f.content.y + self.scroll);
                let base = if mods.ctrl || mods.shift { self.list.selected_entries().map(|e| e.name.clone()).collect() } else { Vec::new() };
                if !(mods.ctrl || mods.shift) {
                    self.list.select_none();
                }
                if double || self.view == View::Columns {
                    return out;
                }
                self.press = Some(Press::Band { x0: cx, y0: cy, x1: cx, y1: cy, base });
            }
            Hit::Scrollbar => {
                if let Some(t) = self.scrollbar() {
                    let grab = if t.contains(t.x + 1.0, y) { y - t.y } else { t.h / 2.0 };
                    self.press = Some(Press::Scrollbar { grab });
                    out.extend(self.mouse_move(x, y, text));
                }
            }
            Hit::Search => {
                if !self.search_focus {
                    self.search_focus = true;
                    self.caret_since = self.time;
                    self.search.select_all();
                } else if let Some(fx) = self.field_x(false) {
                    let i = self.search.index_at(x - fx, |t| text.measure(t, layout::SEARCH_FONT * self.scale, Weight::Regular));
                    if double {
                        self.search.select_all();
                    } else {
                        self.search.select(if mods.shift { self.search.anchor } else { i }, i);
                    }
                    self.caret_since = self.time;
                    self.press = Some(Press::Text { rename: false });
                }
            }
            Hit::Column { col, row } => out.extend(self.focus_column(col, row, x, y)),
            Hit::Caption | Hit::None => {}
            other => self.press = Some(Press::Button(other)),
        }
        out
    }

    pub fn mouse_up(&mut self, x: f32, y: f32, text: &Text) -> Vec<Action> {
        let press = self.press.take();
        let hit = self.hit(x, y, text);
        self.dirty = true;
        match press {
            Some(Press::Item { name, solo, label, narrow, .. }) => {
                if let Some(pos) = self.list.position_of(&name) && hit == Hit::Item(pos) {
                    if narrow {
                        self.list.select_only(pos);
                    } else if solo && label {
                        // A second, slow click on the name of the only selected item renames it.
                        self.slow_rename = Some((name, self.time + SLOW_CLICK));
                    }
                }
                Vec::new()
            }
            Some(Press::Band { .. }) => Vec::new(),
            Some(Press::Button(b)) if b == hit => self.click(b),
            _ => Vec::new(),
        }
    }

    fn click(&mut self, b: Hit) -> Vec<Action> {
        match b {
            Hit::Light(0) => vec![Action::Close],
            Hit::Light(1) => vec![Action::Minimize],
            Hit::Light(_) => vec![Action::Zoom],
            Hit::Back => self.back(),
            Hit::Forward => self.forward(),
            Hit::ViewIcons => self.set_view(View::Icons),
            Hit::ViewList => self.set_view(View::List),
            Hit::ViewColumns => self.set_view(View::Columns),
            Hit::ScopeFolder => {
                self.set_scope(false);
                Vec::new()
            }
            Hit::ScopeSubfolders => {
                self.set_scope(true);
                Vec::new()
            }
            Hit::Preview => self.toggle_preview(),
            Hit::NewFolder => self.new_folder(),
            Hit::SearchClear => {
                self.search = Field::default();
                if !self.searching_deep() {
                    self.list.set_filter("");
                }
                self.search_focus = true;
                self.caret_since = self.time;
                self.clamp_scroll();
                Vec::new()
            }
            Hit::Place(si, pi) => {
                let p = self.sections[si].places[pi].path.clone();
                self.navigate(&p)
            }
            Hit::Eject(si, pi) => vec![Action::Eject(self.sections[si].places[pi].path.clone())],
            Hit::Header(c) => self.sort_by(c),
            Hit::Crumb(i) => {
                let c = self.crumbs();
                match c.get(i) {
                    Some((p, _)) if i + 1 < c.len() => {
                        let p = p.clone();
                        self.navigate(&p)
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    pub fn right_click(&mut self, x: f32, y: f32, text: &Text) -> Vec<Action> {
        let mut out = Vec::new();
        if self.rename.is_some() {
            out.extend(self.commit_rename());
        }
        self.press = None;
        self.slow_rename = None;
        self.select_when_seen = None;
        self.menu_target = None;
        self.dirty = true;
        match self.hit(x, y, text) {
            Hit::Item(pos) => {
                if !self.list.is_selected(pos) {
                    self.list.select_only(pos);
                }
                self.menu_target = self.list.entry(pos).map(|e| e.name.clone());
                out.push(Action::ContextMenu { paths: self.selected_paths(), x, y });
            }
            Hit::Column { col, row } => {
                out.extend(self.focus_column(col, row, x, y));
                self.press = None;
                // A blank spot: the folder's menu, not an item's.
                if row.is_none() {
                    self.list.select_none();
                    self.select_when_seen = None;
                }
                let paths = self.selected_paths();
                self.menu_target = self.list.selected_entries().next().map(|e| e.name.clone());
                out.push(Action::ContextMenu { paths, x, y });
            }
            Hit::Blank => {
                self.list.select_none();
                out.push(Action::ContextMenu { paths: Vec::new(), x, y });
            }
            Hit::Place(si, pi) => {
                let p = self.sections[si].places[pi].path.clone();
                if !p.starts_with("shell:") {
                    out.push(Action::ContextMenu { paths: vec![p], x, y });
                }
            }
            _ => {}
        }
        out
    }

    fn on_label(&self, pos: usize, x: f32, y: f32, text: &Text) -> bool {
        let f = self.frame();
        let s = self.scale;
        let (cx, cy) = (x - f.content.x, y - f.content.y + self.scroll_y());
        match self.view {
            View::Icons => {
                let g = Grid::new(f.content.w, s);
                cy > g.tile(pos).bottom() && g.hit(cx, cy, self.list.len(), |i| self.label_size(i, &g, text)) == Some(pos)
            }
            View::List | View::Columns => {
                let cx = x - self.list_rect().x;
                let x0 = layout::ROW_INSET * s + (layout::COL_PAD + layout::LIST_ICON + 6.0) * s;
                let w = self.list.entry(pos).map(|e| text.measure(&e.name, layout::ROW_FONT * s, Weight::Regular)).unwrap_or(0.0);
                cx >= x0 && cx <= x0 + w
            }
        }
    }

    // -- fields -----------------------------------------------------------

    /// Left edge of the text in the search field (rename = false) or the
    /// rename box, in window pixels.
    pub fn field_x(&self, rename: bool) -> Option<f32> {
        let f = self.frame();
        let s = self.scale;
        if !rename {
            return Some(f.search.x + 30.0 * s);
        }
        self.rename_box(None).map(|r| r.x + 3.0 * s)
    }

    /// The rename box in window pixels; its width follows the text (`text`
    /// None: only its position is wanted).
    pub fn rename_box(&self, text: Option<&Text>) -> Option<Rect> {
        let width = |t: &str| text.map(|tx| tx.measure(t, self.rename_font(), Weight::Regular)).unwrap_or(0.0);
        let r = self.rename.as_ref()?;
        let pos = self.list.position_of(&r.name)?;
        let f = self.frame();
        let s = self.scale;
        let sy = self.scroll_y();
        match self.view {
            View::List | View::Columns => {
                let area = self.list_rect();
                let x = area.x + layout::ROW_INSET * s + (layout::COL_PAD + layout::LIST_ICON + 3.0) * s;
                let y = f.content.y + layout::row_y(pos, s) - sy;
                let name_end = if self.view == View::Columns {
                    area.w - layout::ROW_INSET * s
                } else {
                    let cols = Columns::new(f.content.w, s);
                    cols.cols[0].1 + cols.cols[0].2
                };
                let max = name_end - (x - area.x) - 4.0 * s;
                let w = (width(&r.field.text()) + 12.0 * s).clamp(60.0 * s, max.max(60.0 * s));
                Some(Rect::new(x, y + 1.0 * s, w, layout::ROW_H * s - 2.0 * s))
            }
            View::Icons => {
                let g = Grid::new(f.content.w, s);
                let c = g.cell(pos);
                let t = g.tile(pos);
                let w = (width(&r.field.text()) + 10.0 * s).clamp(60.0 * s, g.pitch_x + 40.0 * s);
                Some(Rect::new(f.content.x + c.x + (c.w - w) / 2.0, f.content.y + t.bottom() + layout::LABEL_GAP * s - sy, w, (layout::LABEL_LINE + 4.0) * s))
            }
        }
    }

    fn rename_box_contains(&self, x: f32, y: f32, text: &Text) -> bool {
        self.rename_box(Some(text)).is_some_and(|r| r.contains(x, y))
    }

    fn rename_font(&self) -> f32 {
        let pt = if self.view == View::Icons { layout::LABEL_FONT } else { layout::ROW_FONT };
        pt * self.scale
    }

    pub fn begin_rename(&mut self, pos: usize) {
        let Some(e) = self.list.entry(pos) else { return };
        let name = e.name.clone();
        let own = model::leaf(&name);
        let mut field = Field::new(own);
        let stem = if e.dir { field.len() } else { model::stem_len(own) };
        field.select(0, stem);
        self.rename = Some(Rename { name, field });
        self.search_focus = false;
        self.caret_since = self.time;
        self.ensure_visible(pos);
        self.dirty = true;
    }

    pub fn commit_rename(&mut self) -> Vec<Action> {
        let Some(r) = self.rename.take() else { return Vec::new() };
        self.dirty = true;
        let typed = r.field.text();
        let to = typed.trim().to_string();
        let own = model::leaf(&r.name);
        if typed == own || to == own || !valid_name(&to) {
            return Vec::new();
        }
        self.rename_action(&r.name, to)
    }

    pub fn cancel_rename(&mut self) {
        if self.rename.take().is_some() {
            self.dirty = true;
        }
    }

    fn filter_changed(&mut self) {
        let t = self.search.text();
        // Search results are not filtered again: the walk matched them.
        if !self.searching_deep() {
            self.list.set_filter(&t);
        }
        self.target = 0.0;
        self.scroll = 0.0;
        if !self.list.is_empty() && self.list.selected_count() == 0 && !t.is_empty() {
            self.list.cursor = None;
        }
        self.dirty = true;
    }

    /// Paste of plain text into whichever field has focus.
    pub fn paste_text(&mut self, text: &str) -> bool {
        let line = text.lines().next().unwrap_or("");
        if let Some(r) = self.rename.as_mut() {
            r.field.insert(line);
        } else if self.search_focus {
            self.search.insert(line);
            self.filter_changed();
        } else {
            return false;
        }
        self.caret_since = self.time;
        self.dirty = true;
        true
    }

    /// Whether a text field has keyboard focus (the host then routes Ctrl+C/V
    /// as text, not files).
    pub fn editing(&self) -> bool {
        self.rename.is_some() || self.search_focus
    }

    pub fn field_selection_text(&self) -> Option<String> {
        if let Some(r) = &self.rename {
            return Some(r.field.selected_text());
        }
        self.search_focus.then(|| self.search.selected_text())
    }

    fn field_key(&mut self, key: u32, mods: Mods) -> Option<Vec<Action>> {
        let rename = self.rename.is_some();
        if !rename && !self.search_focus {
            return None;
        }
        let mut out = Vec::new();
        let mut changed = false;
        {
            let field = if rename { &mut self.rename.as_mut()?.field } else { &mut self.search };
            match key {
                vk::LEFT => field.left(mods.shift, mods.ctrl),
                vk::RIGHT => field.right(mods.shift, mods.ctrl),
                vk::HOME => field.home(mods.shift),
                vk::END => field.end(mods.shift),
                vk::BACK => {
                    field.backspace(mods.ctrl);
                    changed = true;
                }
                vk::DELETE => {
                    field.delete(mods.ctrl);
                    changed = true;
                }
                vk::A if mods.ctrl => field.select_all(),
                vk::X if mods.ctrl => {
                    // The host copies the selection first (field_selection_text).
                    field.insert("");
                    changed = true;
                }
                vk::RETURN | vk::ESCAPE | vk::TAB | vk::UP | vk::DOWN | vk::PRIOR | vk::NEXT => {}
                vk::C | vk::V if mods.ctrl => return Some(out),
                _ if mods.ctrl || mods.alt => return None,
                _ => return Some(out),
            }
        }
        self.caret_since = self.time;
        self.dirty = true;
        match key {
            vk::RETURN if rename => out.extend(self.commit_rename()),
            vk::ESCAPE if rename => self.cancel_rename(),
            vk::TAB if rename => out.extend(self.commit_rename()),
            vk::RETURN => {
                // A typed path goes there, like Finder's Go to Folder.
                let t = self.search.text();
                let t = t.trim();
                if looks_like_path(t) {
                    let p = t.to_string();
                    return Some(self.navigate(&p));
                }
                self.search_focus = false;
                if self.list.selected_count() == 0 && !self.list.is_empty() {
                    self.list.select_only(0);
                }
                out.extend(self.open_selection(false));
            }
            vk::ESCAPE => {
                if self.search.is_empty() {
                    self.search_focus = false;
                } else {
                    self.search = Field::default();
                    self.filter_changed();
                }
            }
            vk::TAB | vk::DOWN if !rename => {
                self.search_focus = false;
                if !self.list.is_empty() {
                    self.list.select_only(0);
                    self.ensure_visible(0);
                }
            }
            vk::UP | vk::DOWN | vk::PRIOR | vk::NEXT => {}
            _ if changed && !rename => self.filter_changed(),
            _ => {}
        }
        Some(out)
    }

    // -- keyboard ---------------------------------------------------------

    /// A key press; returns None when the browser does not use the key (the
    /// host then lets Windows have it, e.g. Alt+F4 or Alt+Space).
    pub fn key(&mut self, key: u32, mods: Mods) -> Option<Vec<Action>> {
        // Any handled key is newer intent than an earlier rename or new
        // folder; the handler may set a fresh one.
        let pending = self.select_when_seen.take();
        let out = self.handle_key(key, mods);
        if out.is_none() {
            self.select_when_seen = pending;
        }
        out
    }

    fn handle_key(&mut self, key: u32, mods: Mods) -> Option<Vec<Action>> {
        if self.quick_look {
            match key {
                vk::ESCAPE | vk::SPACE if !mods.alt => self.set_quick_look(false),
                vk::LEFT | vk::UP | vk::RIGHT | vk::DOWN if !mods.alt && !self.list.is_empty() => {
                    let pos = self.list.cursor.filter(|&c| self.list.is_selected(c))
                        .or_else(|| self.list.selected_positions().first().copied()).unwrap_or_default();
                    let next = if matches!(key, vk::LEFT | vk::UP) {
                        pos.saturating_sub(1)
                    } else {
                        (pos + 1).min(self.list.len() - 1)
                    };
                    self.list.select_only(next);
                    self.ensure_visible(next);
                }
                vk::W if mods.ctrl => return Some(vec![Action::Close]),
                _ if mods.alt => return None,
                _ => {} // Preview is read-only. Never pass Delete or Paste through.
            }
            return Some(Vec::new());
        }
        if let Some(r) = self.field_key(key, mods) {
            return Some(r);
        }
        self.dirty = true;
        let n = self.list.len();
        let cursor = self.list.cursor;
        let ctrl_only = mods.ctrl && !mods.alt;
        let r = match key {
            vk::P if mods.alt && !mods.ctrl && !self.editing() => self.toggle_preview(),
            vk::SPACE if !self.editing() && !mods.ctrl && !mods.alt && !mods.shift
                && (self.type_buf.is_empty() || self.time - self.type_at > TYPE_RESET)
                && self.preview_entry().is_some() => {
                    self.type_buf.clear();
                    self.set_quick_look(true);
                    Vec::new()
                }
            vk::ESCAPE if self.show_preview && self.frame().preview.w > 0.0 => self.toggle_preview(),
            vk::LEFT if mods.alt => self.back(),
            vk::RIGHT if mods.alt => self.forward(),
            vk::UP if mods.alt => self.up(),
            vk::UP if ctrl_only => self.up(),
            vk::DOWN if ctrl_only => self.open_selection(false),
            vk::BACK if !mods.alt => self.back(),
            vk::LEFT if self.view == View::Columns && !mods.alt && !mods.ctrl => self.up(),
            vk::RIGHT if self.view == View::Columns && !mods.alt && !mods.ctrl => self.column_right(),
            vk::RETURN if mods.alt => return None,
            vk::RETURN => self.open_selection(mods.ctrl),
            vk::F2 => {
                if let Some(c) = cursor.filter(|&c| self.list.is_selected(c)).or_else(|| self.list.selected_positions().first().copied()) {
                    self.begin_rename(c);
                }
                Vec::new()
            }
            vk::F5 => vec![Action::Refresh],
            vk::DELETE if !mods.alt => {
                let paths = self.selected_paths();
                if paths.is_empty() { Vec::new() } else { vec![Action::Delete { paths, permanent: mods.shift }] }
            }
            vk::A if ctrl_only => {
                self.list.select_all();
                Vec::new()
            }
            vk::C if ctrl_only && mods.shift => self.copy_as_path(),
            vk::C | vk::X if ctrl_only => {
                let paths = self.selected_paths();
                if paths.is_empty() { Vec::new() } else { vec![Action::Clipboard { paths, cut: key == vk::X }] }
            }
            vk::V if ctrl_only => vec![Action::Paste { into: self.path.clone() }],
            vk::D if ctrl_only && !self.editing() => self.duplicate(),
            vk::Z if ctrl_only && !mods.shift && !self.editing() => self.undo_last(),
            vk::N if ctrl_only && mods.shift => self.new_folder(),
            vk::N if ctrl_only => vec![Action::NewWindow(self.path.clone())],
            vk::W if ctrl_only => vec![Action::Close],
            vk::F | vk::L if ctrl_only => {
                self.search_focus = true;
                self.caret_since = self.time;
                if key == vk::L && self.search.is_empty() {
                    self.search.set_text(&self.path);
                }
                self.search.select_all();
                Vec::new()
            }
            vk::KEY_1 if ctrl_only => self.set_view(View::Icons),
            vk::KEY_2 if ctrl_only => self.set_view(View::List),
            vk::KEY_3 if ctrl_only => self.set_view(View::Columns),
            vk::OEM_PERIOD if ctrl_only && mods.shift => self.toggle_hidden(),
            vk::ESCAPE => {
                self.list.select_none();
                Vec::new()
            }
            vk::HOME | vk::END | vk::PRIOR | vk::NEXT | vk::UP | vk::DOWN | vk::LEFT | vk::RIGHT if n > 0 && !mods.alt => {
                let to = self.key_target(key, cursor, n);
                self.list.move_to(to, mods.shift);
                self.ensure_visible(to);
                Vec::new()
            }
            _ => return None,
        };
        Some(r)
    }

    fn key_target(&self, key: u32, cursor: Option<usize>, n: usize) -> usize {
        let f = self.frame();
        let Some(c) = cursor else {
            return if matches!(key, vk::END | vk::UP | vk::LEFT) { n - 1 } else { 0 };
        };
        let page_rows = match self.view {
            View::List | View::Columns => ((f.content.h / (layout::ROW_H * self.scale)) as usize).saturating_sub(1).max(1),
            View::Icons => ((f.content.h / (layout::CELL_H * self.scale)) as usize).max(1),
        };
        match self.view {
            View::List | View::Columns => match key {
                vk::HOME => 0,
                vk::END => n - 1,
                vk::UP => c.saturating_sub(1),
                vk::DOWN => (c + 1).min(n - 1),
                vk::PRIOR => c.saturating_sub(page_rows),
                vk::NEXT => (c + page_rows).min(n - 1),
                _ => c,
            },
            View::Icons => {
                let g = Grid::new(f.content.w, self.scale);
                match key {
                    vk::HOME => 0,
                    vk::END => n - 1,
                    vk::UP => g.step(c, n, 0, -1),
                    vk::DOWN => g.step(c, n, 0, 1),
                    vk::LEFT => g.step(c, n, -1, 0),
                    vk::RIGHT => g.step(c, n, 1, 0),
                    vk::PRIOR => g.step(c, n, 0, -(page_rows as i32)),
                    vk::NEXT => g.step(c, n, 0, page_rows as i32),
                    _ => c,
                }
            }
        }
    }

    /// Typed text: goes to a focused field, else selects by name.
    pub fn char(&mut self, c: char) -> Vec<Action> {
        if self.quick_look || c.is_control() {
            return Vec::new();
        }
        self.dirty = true;
        self.caret_since = self.time;
        self.select_when_seen = None;
        if let Some(r) = self.rename.as_mut() {
            let mut b = [0u8; 4];
            r.field.insert(c.encode_utf8(&mut b));
            return Vec::new();
        }
        if self.search_focus {
            let mut b = [0u8; 4];
            self.search.insert(c.encode_utf8(&mut b));
            self.filter_changed();
            return Vec::new();
        }
        if c == ' ' && self.type_buf.is_empty() {
            return Vec::new();
        }
        if self.time - self.type_at > TYPE_RESET {
            self.type_buf.clear();
        }
        self.type_at = self.time;
        self.type_buf.extend(c.to_lowercase());
        if let Some(p) = self.list.find_prefix(&self.type_buf) {
            self.list.select_only(p);
            self.ensure_visible(p);
        }
        Vec::new()
    }

    // -- drag and drop ----------------------------------------------------

    /// A drag from another app (or this window) moves over window pixel
    /// `x, y`: returns the folder a drop would go into.
    pub fn drag_over(&mut self, x: f32, y: f32, text: &Text) -> Option<String> {
        let (target, path) = match self.hit(x, y, text) {
            Hit::Column { col, row } => (None, self.column_target(col, row).map(|(folder, item)| match item {
                Some((name, true)) => model::join(&folder, &name),
                _ => folder,
            })),
            Hit::Item(pos) if self.list.entry(pos).is_some_and(|e| e.dir) => {
                (Some(Some(pos)), self.list.entry(pos).map(|e| self.path_of(e)))
            }
            Hit::Place(si, pi) if !self.sections[si].places[pi].path.starts_with("shell:") => {
                (None, Some(self.sections[si].places[pi].path.clone()))
            }
            Hit::Item(_) | Hit::Blank | Hit::Scrollbar if self.load == Load::Done => (Some(None), Some(self.path.clone())),
            _ => (None, None),
        };
        if self.drop_hover != target {
            self.drop_hover = target;
            self.dirty = true;
        }
        path
    }

    pub fn drag_leave(&mut self) {
        if self.drop_hover.is_some() {
            self.drop_hover = None;
            self.dirty = true;
        }
    }

    // -- icons ------------------------------------------------------------

    /// The icon cache key of an entry at the current view size, and whether
    /// it wants a thumbnail. Folders use our own art (None).
    pub fn icon_key(&self, e: &Entry) -> Option<(String, u32, bool)> {
        self.icon_key_in(&self.path, e)
    }

    pub(super) fn icon_key_in(&self, dir: &str, e: &Entry) -> Option<(String, u32, bool)> {
        if e.dir {
            return None;
        }
        let px = match self.view {
            View::Icons => layout::ICON,
            View::List | View::Columns => layout::LIST_ICON,
        } * self.scale;
        let sizes: &[u32] = if self.view == View::Icons { &[48, 64, 96, 128, 256] } else { &[16, 20, 24, 32, 48] };
        let size = sizes.iter().copied().find(|&s| s as f32 >= px).unwrap_or(*sizes.last().unwrap_or(&256));
        let ext = e.ext.as_str();
        // Size and time in the key: a rewritten file gets a new picture.
        let own = || format!("{}:{}:{}", e.modified, e.size, model::join(dir, &e.lower));
        if self.view == View::Icons && THUMBS.contains(&ext) {
            let key = format!("t{size}:{}", own());
            if !matches!(self.icons.get(&key), Some(IconSlot::Missing)) {
                return Some((key, size, true));
            }
        }
        if OWN_ICON.contains(&ext) {
            return Some((format!("p{size}:{}", own()), size, false));
        }
        Some((format!("e{size}:{ext}"), size, false))
    }

    /// Keep a single high-resolution preview per window and at most one
    /// request in flight. Holding the arrow keys cannot flood the icon worker.
    fn request_preview(&mut self, out: &mut Vec<IconRequest>) {
        let identity = self.preview_entry().filter(|e| !e.dir && THUMBS.contains(&e.ext.as_str())).map(|e| {
            let path = self.path_of(e);
            (format!("{}:{}:{path}", e.modified, e.size), path)
        });
        let size = if self.quick_look || self.look_phase > 0.0
            || self.preview_key.as_deref().zip(identity.as_ref()).is_some_and(|(key, (id, _))| {
                key.strip_prefix("q:768:") == Some(id.as_str())
            })
        {
            768
        } else {
            256
        };
        let request = identity.map(|(id, path)| (format!("q:{size}:{id}"), path));
        if request.as_ref().map(|(key, _)| key) != self.preview_key.as_ref()
            && let Some(previous) = self.preview_key.take()
        {
            let old = self.icons.remove(&previous);
            let same_photo = request.as_ref().is_some_and(|(next, _)| {
                next.splitn(3, ':').nth(2) == previous.splitn(3, ':').nth(2)
            });
            self.preview_fallback = if same_photo {
                match old {
                    Some(IconSlot::Ready(img)) => Some(img),
                    _ => self.preview_fallback.take(),
                }
            } else {
                None
            };
        }
        if self.preview_pending || self.preview_key.is_some() {
            return;
        }
        if let Some((key, path)) = request {
            self.preview_key = Some(key.clone());
            self.preview_pending = true;
            self.put_icon(key.clone(), IconSlot::Pending);
            out.push(IconRequest { key, path, size, thumbnail: true });
        }
    }

    pub(super) fn preview_image(&self) -> Option<&Image> {
        let key = self.preview_key.as_ref()?;
        match self.icons.get(key) {
            Some(IconSlot::Ready(img)) => Some(img),
            _ => self.preview_fallback.as_deref(),
        }
    }

    /// Animation frames can compare this cheap signature before asking for
    /// icons. Moving a lens, fading a pane, or sub-row scrolling doesn't
    /// require reconstructing keys for every item on the screen.
    pub fn icon_frame(&self) -> (std::ops::Range<usize>, bool, bool) {
        let f = self.frame();
        let sy = self.scroll_y();
        let n = self.list.len();
        let range = match self.view {
            View::Icons => Grid::new(f.content.w, self.scale).range(sy, sy + f.content.h, n),
            View::List | View::Columns => layout::row_range(sy, sy + f.content.h, n, self.scale),
        };
        let look = self.quick_look || self.look_phase > 0.0;
        let pane = if self.view == View::Columns {
            self.child_column() == columns::Child::Preview
        } else {
            f.preview.w > 0.0 || self.motion.inspector(false) > 0.0
        };
        (range, pane || look, look)
    }

    /// Icons the visible items need that nobody has asked for yet; they are
    /// marked pending.
    pub fn icon_requests(&mut self) -> Vec<IconRequest> {
        let (range, preview, _) = self.icon_frame();
        let mut out = Vec::new();
        if self.quick_look && self.preview_entry().is_none() {
            self.set_quick_look(false);
        }
        if preview {
            self.request_preview(&mut out);
        } else if let Some(previous) = self.preview_key.take() {
            self.icons.remove(&previous);
            self.preview_fallback = None;
        }
        let mut wanted: Vec<(String, IconRequest)> = range
            .filter_map(|pos| {
                let e = self.list.entry(pos)?;
                let (key, size, thumbnail) = self.icon_key(e)?;
                Some((key.clone(), IconRequest { key, path: self.path_of(e), size, thumbnail }))
            })
            .collect();
        wanted.extend(self.column_icons());
        self.visible_keys = wanted.iter().map(|w| w.0.clone()).collect();
        for (key, request) in wanted {
            if !self.icons.contains_key(&key) {
                out.push(request);
                self.put_icon(key, IconSlot::Pending);
            }
        }
        out
    }

    fn put_icon(&mut self, key: String, slot: IconSlot) {
        let cost = match &slot {
            // Pixels plus mip levels; the floor bounds the number of keys.
            IconSlot::Ready(img) => (img.base().width() * img.base().height()) as usize * 16 / 3,
            _ => 0,
        } + 1024;
        let (visible, preview) = (&self.visible_keys, &self.preview_key);
        self.icons.insert(key, slot, cost, |k| visible.contains(k) || preview.as_deref() == Some(k));
    }

    /// An icon arrived (None: the shell had none).
    pub fn icon_loaded(&mut self, key: String, img: Option<Rc<Image>>) {
        if key.starts_with("q:") {
            self.preview_pending = false;
            if self.preview_key.as_ref() != Some(&key) {
                // A stale completion opens the slot for the latest selection.
                self.dirty = true;
                return;
            }
            if img.is_some() {
                let upgrading = self.preview_fallback.take().is_some();
                if !upgrading && !self.quick_look && self.frame().preview.w > 0.0 {
                    self.motion.thumbnail_arrived(!self.reduce_motion);
                }
            }
        }
        // Evicted while it was loading: ask again if it comes back into view.
        if !self.icons.contains_key(&key) {
            return;
        }
        self.put_icon(key, img.map(IconSlot::Ready).unwrap_or(IconSlot::Missing));
        self.image_epoch = self.image_epoch.wrapping_add(1);
        self.dirty = true;
    }
}

pub(super) fn sheet_close(sheet: Rect, s: f32) -> Rect {
    Rect::new(sheet.x + 10.0 * s, sheet.y + 8.0 * s, 26.0 * s, 26.0 * s)
}

/// "C:\x", "\\server\share", "D:" — text the search field treats as a path.
pub fn looks_like_path(t: &str) -> bool {
    let b = t.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')) || t.starts_with("\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::model::Entry;

    fn browser() -> Browser {
        let mut b = Browser::new(&FileStrings::EN, Rc::new(Art::new()), 1000.0, 600.0, 1.0);
        let _ = b.navigate("C:\\Users\\me");
        b.loaded((0..50).map(|i| Entry::new(format!("file{i}.txt"), false, i, 0, 0)).collect(), Vec::new(), true, Some(1));
        b
    }

    thread_local! {
        static TEXT: Text = Text::bundled();
    }

    /// Runs `f` with the bundled font, standing in for the host's text.
    fn with_text<R>(f: impl FnOnce(&Text) -> R) -> R {
        TEXT.with(|t| f(t))
    }

    #[test]
    fn navigate_and_history() {
        let mut b = browser();
        assert_eq!(b.navigate("C:\\Users\\me\\Docs"), vec![Action::Navigate("C:\\Users\\me\\Docs".into())]);
        assert!(b.can_back());
        assert_eq!(b.load, Load::Loading);
        assert_eq!(b.back(), vec![Action::Navigate("C:\\Users\\me".into())]);
        assert_eq!(b.up(), vec![Action::Navigate("C:\\Users".into())]);
        // Coming up selects the folder we left once it is listed.
        b.loaded(vec![Entry::new("me", true, 0, 0, 0), Entry::new("you", true, 0, 0, 0)], Vec::new(), true, None);
        assert_eq!(b.selected_paths(), ["C:\\Users\\me"]);
        assert_eq!(b.navigate("C:\\users"), vec![Action::Refresh]);
        assert_eq!(b.navigate("shell:RecycleBinFolder"), vec![Action::ShellOpen("shell:RecycleBinFolder".into())]);
    }

    #[test]
    fn click_select_and_open() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            let f = b.frame();
            let y = f.content.y + layout::row_y(3, 1.0) + 5.0;
            let x = f.content.x + 300.0;
            assert_eq!(b.hit(x, y, m), Hit::Item(3));
            b.mouse_down(x, y, Mods::default(), false, m);
            b.mouse_up(x, y, m);
            assert_eq!(b.list.selected_positions(), [3]);
            let y2 = f.content.y + layout::row_y(6, 1.0) + 5.0;
            b.mouse_down(x, y2, Mods { shift: true, ..Mods::default() }, false, m);
            b.mouse_up(x, y2, m);
            assert_eq!(b.list.selected_positions(), [3, 4, 5, 6]);
            let acts = b.mouse_down(x, y2, Mods::default(), true, m);
            assert_eq!(acts.len(), 1);
            assert!(matches!(&acts[0], Action::OpenFiles(p) if p.len() == 4));
        })
    }

    #[test]
    fn drag_starts_after_threshold() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            let f = b.frame();
            let (x, y) = (f.content.x + 300.0, f.content.y + layout::row_y(2, 1.0) + 5.0);
            b.mouse_down(x, y, Mods::default(), false, m);
            assert!(b.mouse_move(x + 2.0, y, m).is_empty());
            let a = b.mouse_move(x + 10.0, y + 4.0, m);
            assert_eq!(a, vec![Action::DragOut(vec!["C:\\Users\\me\\file2.txt".into()])]);
        })
    }

    #[test]
    fn rubber_band_in_icons() {
        with_text(|m| {
            let mut b = browser();
            let f = b.frame();
            let g = Grid::new(f.content.w, 1.0);
            // Start in the gap left of the first tile, drag over two rows.
            let (x0, y0) = (f.content.x + 3.0, f.content.y + 3.0);
            assert_eq!(b.hit(x0, y0, m), Hit::Blank);
            b.mouse_down(x0, y0, Mods::default(), false, m);
            let t = g.tile(g.cols + 1);
            b.mouse_move(f.content.x + t.x + 5.0, f.content.y + t.y + 5.0, m);
            let sel = b.list.selected_positions();
            assert_eq!(sel, [0, 1, g.cols, g.cols + 1]);
            b.mouse_up(f.content.x + t.x + 5.0, f.content.y + t.y + 5.0, m);
            assert!(b.band().is_none());
        })
    }

    #[test]
    fn keyboard() {
        let mut b = browser();
        let _ = b.set_view(View::List);
        b.key(vk::DOWN, Mods::default());
        assert_eq!(b.list.selected_positions(), [0]);
        b.key(vk::DOWN, Mods { shift: true, ..Mods::default() });
        b.key(vk::DOWN, Mods { shift: true, ..Mods::default() });
        assert_eq!(b.list.selected_positions(), [0, 1, 2]);
        b.key(vk::END, Mods::default());
        assert_eq!(b.list.selected_positions(), [49]);
        assert!(b.target > 0.0);
        assert_eq!(b.key(vk::DELETE, Mods { shift: true, ..Mods::default() }), Some(vec![Action::Delete { paths: vec!["C:\\Users\\me\\file49.txt".into()], permanent: true }]));
        assert_eq!(b.key(vk::C, Mods { ctrl: true, ..Mods::default() }), Some(vec![Action::Clipboard { paths: vec!["C:\\Users\\me\\file49.txt".into()], cut: false }]));
        assert_eq!(b.key(vk::UP, Mods { alt: true, ..Mods::default() }), Some(vec![Action::Navigate("C:\\Users".into())]));
        assert_eq!(b.key(0x73, Mods { alt: true, ..Mods::default() }), None);
    }

    #[test]
    fn duplicate_copy_path_and_undo_keys() {
        let mut b = browser();
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        b.list.select_only(1);
        let p = vec!["C:\\Users\\me\\file1.txt".to_string()];
        assert_eq!(b.key(vk::D, ctrl), Some(vec![Action::Duplicate(p.clone())]));
        assert_eq!(b.key(vk::C, Mods { shift: true, ..ctrl }), Some(vec![Action::CopyAsPath(p.clone())]));
        assert_eq!(b.key(vk::Z, ctrl), Some(vec![]));
        let step = undo::Step::Created { path: "x".into(), stamp: undo::Stamp { dir: false, len: 0, modified: 0 } };
        b.undo.push(vec![step.clone()]);
        // In a text field Ctrl+Z must not touch files.
        b.begin_rename(1);
        assert!(b.key(vk::Z, ctrl).unwrap_or_default().is_empty());
        b.cancel_rename();
        assert_eq!(b.key(vk::Z, ctrl), Some(vec![Action::Undo(vec![step])]));
        let a = b.new_folder_with_selection();
        assert_eq!(a, vec![Action::NewFolderWith { dir: "C:\\Users\\me".into(), name: "New Folder With Items".into(), paths: p }]);
    }

    #[test]
    fn type_to_select_and_search() {
        let mut b = browser();
        b.char('f');
        b.char('i');
        b.char('l');
        b.char('e');
        b.char('4');
        assert_eq!(b.list.selected_entries().next().unwrap().name, "file4.txt");
        b.key(vk::F, Mods { ctrl: true, ..Mods::default() });
        for c in "file1".chars() {
            b.char(c);
        }
        assert_eq!(b.list.len(), 11);
        b.key(vk::ESCAPE, Mods::default());
        assert_eq!(b.list.len(), 50);
        assert!(b.search_focus);
        b.key(vk::ESCAPE, Mods::default());
        assert!(!b.search_focus);
    }

    #[test]
    fn rename_flow() {
        let mut b = browser();
        b.list.select_only(4);
        b.key(vk::F2, Mods::default());
        let (name, field) = b.renaming().unwrap();
        assert_eq!(name, "file4.txt");
        assert_eq!(field.selected_text(), "file4");
        for c in "report".chars() {
            b.char(c);
        }
        let a = b.key(vk::RETURN, Mods::default()).unwrap();
        assert_eq!(a, vec![Action::Rename { path: "C:\\Users\\me\\file4.txt".into(), to: "report.txt".into() }]);
        // The watcher's refresh brings the new name; it gets selected.
        let mut entries: Vec<Entry> = b.list.entries.clone();
        entries.retain(|e| e.name != "file4.txt");
        entries.push(Entry::new("report.txt", false, 1, 0, 0));
        b.replaced(entries, Vec::new(), None);
        assert_eq!(b.list.selected_entries().next().unwrap().name, "report.txt");
    }

    #[test]
    fn new_folder_names_and_rename() {
        let mut b = browser();
        assert_eq!(b.new_folder_name(), "New Folder");
        let a = b.new_folder();
        assert_eq!(a, vec![Action::NewFolder { path: "C:\\Users\\me\\New Folder".into() }]);
        let mut entries = b.list.entries.clone();
        entries.push(Entry::new("New Folder", true, 0, 0, 0));
        b.replaced(entries, Vec::new(), None);
        assert_eq!(b.renaming().map(|r| r.0), Some("New Folder"));
        assert_eq!(b.new_folder_name(), "New Folder (2)");
    }

    #[test]
    fn slow_second_click_renames() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            let f = b.frame();
            let (x, y) = (f.content.x + 40.0, f.content.y + layout::row_y(1, 1.0) + 5.0);
            b.mouse_down(x, y, Mods::default(), false, m);
            b.mouse_up(x, y, m);
            for _ in 0..16 {
                b.tick(0.05);
            }
            b.mouse_down(x, y, Mods::default(), false, m);
            b.mouse_up(x, y, m);
            assert!(b.renaming().is_none());
            for _ in 0..12 {
                b.tick(0.05);
            }
            assert_eq!(b.renaming().map(|r| r.0), Some("file1.txt"));
        })
    }

    #[test]
    fn smooth_wheel_settles() {
        let mut b = browser();
        let _ = b.set_view(View::List);
        b.wheel(100.0, true);
        assert!(b.animating());
        for _ in 0..30 {
            b.tick(0.016);
        }
        assert_eq!(b.scroll_y(), 100.0);
        b.wheel(10_000.0, false);
        assert_eq!(b.scroll_y(), b.max_scroll().round());
    }

    #[test]
    fn preview_toggles_preserve_selection_and_field_input() {
        let mut b = browser();
        b.list.select_only(23);
        let m = Mods::default();
        with_text(|text| {
            let r = b.frame().preview_button;
            assert_eq!(b.hit(r.x + 5.0, r.y + 5.0, text), Hit::Preview);
            b.mouse_down(r.x + 5.0, r.y + 5.0, m, false, text);
            b.mouse_up(r.x + 5.0, r.y + 5.0, text);
            let f = b.frame();
            assert!(b.show_preview && f.preview.w > 0.0);
            assert_eq!(b.hit(f.preview.x + 5.0, f.preview.y + 5.0, text), Hit::None);
            assert_eq!(b.preview_entry().unwrap().name, "file23.txt");
        });
        b.resize(640.0, 540.0, 1.0);
        assert!(b.show_preview && b.frame().preview.w == 0.0);
        b.resize(1060.0, 640.0, 1.0);
        assert!(b.frame().preview.w > 0.0);
        b.key(vk::ESCAPE, m);
        assert!(!b.show_preview && b.list.is_selected(23));
        b.key(vk::P, Mods { alt: true, ..m });
        assert!(b.show_preview);
        b.key(vk::P, Mods { alt: true, ..m });
        assert!(!b.show_preview);
        b.begin_rename(23);
        b.key(vk::SPACE, m);
        b.char(' ');
        assert!(!b.show_preview && b.renaming().unwrap().1.text().contains(' '));
    }

    #[test]
    fn chrome_motion_never_defers_the_new_layout_or_keeps_a_timer_when_done() {
        let mut b = browser();
        b.sections = vec![Section { title: "Places", places: vec![
            Place { name: "A".into(), path: "C:\\Users\\me".into(), icon: PlaceIcon::Home, eject: false },
            Place { name: "B".into(), path: "C:\\other".into(), icon: PlaceIcon::Home, eject: false },
        ] }];
        let old_y = b.active_place_y(&b.path).unwrap();
        b.navigate("C:\\other");
        assert_eq!(b.motion.sidebar.value, old_y);
        let new_y = b.active_place_y(&b.path).unwrap();
        assert_eq!(b.motion.sidebar.target, new_y);
        b.loaded(vec![Entry::new("item.txt", false, 16, 1, 0)],vec![],true,None);
        b.set_view(View::List);
        b.list.select_only(0);
        b.toggle_preview();
        assert!(b.frame().preview.w > 0.0 && b.frame().header.h > 0.0 && b.list.is_selected(0));
        assert!(b.animating());
        b.tick(0.05);
        assert!(b.motion.sidebar.value > old_y && b.motion.sidebar.value < new_y);
        assert!(b.motion.segment.value > 0.0 && b.motion.segment.value < 1.0);
        assert!(b.motion.inspector(true) > 0.0 && b.motion.inspector(true) < 1.0);
        b.set_reduce_motion(true);
        assert!(!b.animating() && b.timer_ms() == 0);
        assert_eq!(b.motion.sidebar.value, new_y);
        assert_eq!(b.motion.inspector(true), 1.0);
        assert_eq!(b.motion.segment.value, 1.0);
    }

    #[test]
    fn all_visible_transitions_use_frames_and_caret_does_not() {
        let fresh = || {
            let b = browser();
            assert_eq!(b.timer_ms(), 0);
            b
        };
        let mut b = fresh();
        b.navigate("C:/next");
        b.loaded(vec![Entry::new("one.txt", false, 1, 0, 0)], vec![], true, None);
        assert_eq!(b.timer_ms(), 15, "new listing reveal was stuck on the idle timer");
        let mut b = fresh();
        b.key(vk::KEY_2, Mods { ctrl: true, ..Default::default() });
        assert_eq!(b.timer_ms(), 15, "list/grid");
        let mut b = fresh();
        b.toggle_preview();
        assert_eq!(b.timer_ms(), 15, "inspector opening");
        b.tick(0.06);
        let at_reverse = b.motion.inspector(true);
        assert!((0.0..1.0).contains(&at_reverse));
        let content_open = b.frame().content.w;
        b.toggle_preview();
        assert_eq!(b.motion.inspector(false), at_reverse);
        assert!(b.frame().content.w > content_open && b.frame().preview.w == 0.0);
        b.tick(0.02);
        assert!(b.motion.inspector(false) < at_reverse);
        b.tick(0.4);
        assert_eq!(b.motion.inspector(false), 0.0);
        assert_eq!(b.timer_ms(), 0);
        let mut b = fresh();
        b.list.select_only(1);
        b.key(vk::SPACE, Mods::default());
        assert_eq!(b.timer_ms(), 15, "Quick Look");
        b.tick(0.23);
        assert_eq!(b.timer_ms(), 0);
        let mut b = fresh();
        b.key(vk::F, Mods { ctrl: true, ..Default::default() });
        assert!(!b.frame_motion());
        assert_eq!(b.timer_ms(), 80, "caret alone uses the slow clock");
    }

    #[test]
    fn large_quick_look_keeps_the_sheet_without_animating_excessive_pixels() {
        let mut b = browser();
        b.resize(3400.0, 2100.0, 2.0);
        b.list.select_only(1);
        assert!(b.frame().quick_look_layer().is_none());
        b.key(vk::SPACE, Mods::default());
        assert!(b.quick_look);
        assert_eq!(b.look_phase, 1.0);
        assert!(!b.frame_motion());
        b.key(vk::ESCAPE, Mods::default());
        assert!(!b.quick_look);
        assert_eq!(b.look_phase, 0.0);
    }

    #[test]
    fn inspector_photo_is_kept_until_quick_look_upgrade_finishes() {
        let mut b = browser();
        b.loaded(vec![Entry::new("fixture.png", false, 12, 3, 0)], vec![], true, None);
        b.list.select_only(b.list.position_of("fixture.png").unwrap());
        b.toggle_preview();
        let initial = b.icon_requests().into_iter().find(|r| r.key.starts_with("q:")).unwrap();
        assert_eq!(initial.size, 256);
        let small = Rc::new(Image::new(tiny_skia::Pixmap::new(8, 8).unwrap()));
        b.icon_loaded(initial.key, Some(small.clone()));
        b.tick(0.2);
        b.key(vk::SPACE, Mods::default());
        let next = b.icon_requests().into_iter().find(|r| r.key.starts_with("q:")).unwrap();
        assert_eq!(next.size, 768);
        assert!(std::ptr::eq(b.preview_image().unwrap(), small.as_ref()));
        let full = Rc::new(Image::new(tiny_skia::Pixmap::new(16, 16).unwrap()));
        b.icon_loaded(next.key, Some(full.clone()));
        assert!(std::ptr::eq(b.preview_image().unwrap(), full.as_ref()));
        b.key(vk::ESCAPE, Mods::default());
        b.tick(0.2);
        assert!(!b.icon_requests().iter().any(|r| r.key.starts_with("q:")));
        assert!(std::ptr::eq(b.preview_image().unwrap(), full.as_ref()));
    }

    #[test]
    fn quick_look_is_read_only_interruptible_and_honours_reduced_motion() {
        let mut b = browser();
        let m = Mods::default();
        b.list.select_only(1);
        b.key(vk::SPACE, m);
        assert!(b.quick_look && b.animating());
        b.tick(0.05);
        let phase = b.look_phase;
        b.key(vk::ESCAPE, m);
        assert!(!b.quick_look && b.look_phase == phase);
        b.tick(0.02);
        assert!(b.look_phase < phase);
        b.set_reduce_motion(true);
        assert!(b.look_phase == 0.0 && !b.animating());
        b.key(vk::SPACE, m);
        assert_eq!(b.look_phase, 1.0);
        b.key(vk::RIGHT, m);
        assert!(b.list.is_selected(2));
        assert!(b.key(vk::DELETE, m).unwrap().is_empty());
        assert!(b.key(vk::V, Mods { ctrl: true, ..m }).unwrap().is_empty());
        with_text(|text| {
            assert!(b.drag_over(325.0, 266.0, text).is_none());
            b.mouse_down(12.0, 12.0, m, false, text);
        });
        assert!(!b.quick_look && b.list.is_selected(2));
        b.wheel(150.0, true);
        assert_eq!(b.scroll_y(), 150.0);
    }

    #[test]
    fn stale_preview_completions_are_discarded_and_selection_is_coalesced() {
        let mut b = browser();
        b.list.set_entries((1..=4).map(|i| Entry::new(format!("{i}.jpg"), false, i, 0, 0)).collect());
        b.set_view(View::List);
        b.toggle_preview();
        b.list.select_only(0);
        let request = b.icon_requests().into_iter().find(|r| r.thumbnail).unwrap();
        assert_eq!(request.size, 256);
        for pos in [1, 2, 3] {
            b.list.select_only(pos);
            assert!(b.icon_requests().is_empty());
        }
        b.icon_loaded(request.key, None);
        let requests = b.icon_requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].path.ends_with("4.jpg"));
        b.icon_loaded(requests[0].key.clone(), None);
        assert!(b.icon_requests().is_empty());
        b.list.select_all();
        b.icon_requests();
        assert!(b.preview_key.is_none());
        assert!(!b.icons.keys().any(|k| k.starts_with("q:")));
    }

    #[test]
    fn idle_scrollbar_does_not_render_and_precision_input_interrupts_wheel() {
        let mut b = browser();
        b.wheel(250.0, true);
        b.tick(0.016);
        let prev = b.scroll;
        b.wheel(3.0, false);
        assert_eq!(b.scroll, prev + 3.0);
        b.dirty = false;
        for _ in 0..50 {
            b.tick(0.016);
            assert!(!b.dirty);
        }
        for _ in 0..30 {
            b.tick(0.016);
        }
        assert!(b.dirty && b.timer_ms() == 0);
    }

    fn row(b: &Browser, pos: usize) -> (f32, f32) {
        let f = b.frame();
        (f.content.x + 300.0, f.content.y + layout::row_y(pos, 1.0) + 5.0)
    }

    fn renamed(b: &Browser, from: &str, to: &str) -> Vec<Entry> {
        let mut v = b.list.entries.clone();
        v.retain(|e| e.name != from);
        v.push(Entry::new(to, false, 1, 0, 0));
        v
    }

    #[test]
    fn late_refresh_does_not_reselect_a_renamed_file_after_input() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            b.list.select_only(4);
            b.begin_rename(4);
            b.char('z');
            // Committed by clicking another file.
            let (x, y) = row(&b, 9);
            let out = b.mouse_down(x, y, Mods::default(), false, m);
            assert!(matches!(out.first(), Some(Action::Rename { .. })));
            b.mouse_up(x, y, m);
            let target = b.selected_paths();
            let v = renamed(&b, "file4.txt", "z.txt");
            b.replaced(v, Vec::new(), None);
            assert_eq!(b.selected_paths(), target);
            // The same after a key press.
            b.list.select_only(0);
            b.begin_rename(0);
            b.char('y');
            b.key(vk::RETURN, Mods::default());
            b.key(vk::DOWN, Mods::default());
            let target = b.selected_paths();
            let v = renamed(&b, "file0.txt", "y.txt");
            b.replaced(v, Vec::new(), None);
            assert_eq!(b.selected_paths(), target);
        })
    }

    #[test]
    fn a_rename_onto_an_existing_name_does_not_select_that_file() {
        let mut b = browser();
        b.list.select_only(4);
        b.begin_rename(4);
        for c in "file7".chars() {
            b.char(c);
        }
        assert_eq!(b.key(vk::RETURN, Mods::default()).map(|a| a.len()), Some(1));
        let same = b.list.entries.clone();
        b.replaced(same, Vec::new(), None);
        assert_eq!(b.list.selected_entries().next().unwrap().name, "file4.txt");
    }

    #[test]
    fn a_failed_operation_forgets_the_awaited_name() {
        let mut b = browser();
        b.new_folder();
        b.forget_pending_select();
        let mut v = b.list.entries.clone();
        v.push(Entry::new("New Folder", true, 0, 0, 0));
        b.replaced(v, Vec::new(), None);
        assert!(b.renaming().is_none() && b.selected_paths().is_empty());
    }

    #[test]
    fn a_refresh_during_a_press_keeps_the_drag_on_the_same_file() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            let (x, y) = row(&b, 2);
            b.mouse_down(x, y, Mods::default(), false, m);
            let mut v = b.list.entries.clone();
            v.push(Entry::new("aaa.txt", false, 1, 0, 0));
            b.replaced(v.clone(), Vec::new(), None);
            let a = b.mouse_move(x + 20.0, y, m);
            assert_eq!(a, vec![Action::DragOut(vec!["C:\\Users\\me\\file2.txt".into()])]);
            b.mouse_down(x, y, Mods::default(), false, m);
            let pressed = b.list.entry(2).unwrap().name.clone();
            v.retain(|e| e.name != pressed);
            b.replaced(v, Vec::new(), None);
            assert!(b.mouse_move(x + 20.0, y, m).is_empty());
        })
    }

    #[test]
    fn menu_rename_targets_the_clicked_item() {
        with_text(|m| {
            let mut b = browser();
            let _ = b.set_view(View::List);
            b.list.click(1, false, false);
            b.list.click(6, false, true);
            let (x, y) = row(&b, 4);
            b.right_click(x, y, m);
            assert!(b.menu_on_item());
            b.rename_menu_target();
            assert_eq!(b.renaming().map(|r| r.0.to_string()), b.list.entry(4).map(|e| e.name.clone()));
            b.cancel_rename();
            b.list.set_entries(vec![Entry::new("only.txt", false, 1, 0, 0)]);
            let (x, y) = row(&b, 5);
            b.right_click(x, y, m);
            assert!(!b.menu_on_item());
        })
    }

    #[test]
    fn thumbnails_follow_file_changes_and_stay_bounded() {
        let mut b = browser();
        b.list.set_entries(vec![Entry::new("a.png", false, 10, 1, 0)]);
        let first = b.icon_requests().remove(0).key;
        b.list.set_entries(vec![Entry::new("a.png", false, 10, 2, 0)]);
        assert_ne!(b.icon_requests().remove(0).key, first);
        let big = Rc::new(Image::new(tiny_skia::Pixmap::new(256, 256).unwrap()));
        for i in 0..400 {
            b.list.set_entries(vec![Entry::new(format!("{i}.png"), false, 10, 1, 0)]);
            for r in b.icon_requests() {
                b.icon_loaded(r.key, Some(big.clone()));
            }
        }
        assert!(b.icons.total() <= ICON_BUDGET && b.icons.len() < 300);
    }

    #[test]
    fn icons_requested_once_per_key() {
        let mut b = browser();
        let r = b.icon_requests();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].key, "e64:txt");
        assert!(b.icon_requests().is_empty());
        b.icon_loaded("e64:txt".into(), None);
        assert!(b.icon_requests().is_empty());
    }

    #[test]
    fn paths_typed_into_search() {
        assert!(looks_like_path("C:\\Windows"));
        assert!(looks_like_path("d:"));
        assert!(looks_like_path("\\\\nas\\share"));
        assert!(!looks_like_path("report"));
    }
}
