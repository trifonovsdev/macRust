//! The Settings window in the style of macOS 26 System Settings: floating
//! sidebar, grouped rows, live controls. The host feeds it input and writes
//! the [`Event::Change`]s to settings.txt.
//!
//! Sizes in points are measured on a macOS 26.0 screenshot of System Settings
//! (MacRumors, "macOS Tahoe's new theming system", June 2025, 1.088 px/pt):
//! window 715 x 625, sidebar inset 8 and ~215 wide, sidebar rows 32 with a
//! 20 pt tile, card rows 37, card margin 20, text inset 10, switch 36 x 16,
//! pop-up chevron disc 17.5, light-mode fills. The dark palette, the slider,
//! the segmented control, hover and focus looks are inferred.

use std::collections::BTreeMap;

use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};

use crate::files::art::light_glyph;
use crate::gfx::{self, fade, rgba};
use crate::menu::{MenuEntry, MenuEvent, PopupMenu};
use crate::strings::SettingsStrings;
use crate::text::{Text, Weight};
use crate::{Ctx, Key, Mods, glyphs};

pub const WINDOW_W: f32 = 715.0;
pub const WINDOW_H: f32 = 625.0;
pub const MIN_W: f32 = 660.0;
pub const MIN_H: f32 = 420.0;

const INSET: f32 = 8.0;
const SIDEBAR_W: f32 = 215.0;
const SIDEBAR_R: f32 = 18.0;
const TOOLBAR_H: f32 = 52.0;
/// The Finder's traffic lights.
const LIGHT_D: f32 = crate::files::layout::LIGHT_D;
const LIGHT_PITCH: f32 = crate::files::layout::LIGHT_PITCH;
const LIGHT_X: f32 = crate::files::layout::LIGHT_X;
const LIGHT_CY: f32 = crate::files::layout::LIGHT_CY;

const SB_TOP: f32 = 56.0;
const SB_ROW: f32 = 32.0;
const SB_PILL: f32 = 30.0;
const SB_PILL_R: f32 = 8.0;
const SB_GAP: f32 = 13.0;
const SB_TILE: f32 = 20.0;

const MARGIN: f32 = 20.0;
/// Cards stop growing here; the column stays centred in a wider window.
const CARD_MAX: f32 = 600.0;
const ROW_H: f32 = 37.0;
const NOTE_FONT: f32 = 11.0;
const NOTE_LINE: f32 = 14.0;
const FONT: f32 = 13.0;
const PAD: f32 = 10.0;
const CARD_R: f32 = 11.0;
const GROUP_GAP: f32 = 18.0;
const HEADER_H: f32 = 30.0;
const SWITCH_W: f32 = 36.0;
const SWITCH_H: f32 = 16.0;
const SLIDER_W: f32 = 165.0;
/// Room for "160 pt" left of a slider.
const VALUE_W: f32 = 48.0;
const SEG_W: f32 = 64.0;
const SEG_H: f32 = 22.0;
const CHEVRON_D: f32 = 17.5;
const BUTTON_H: f32 = 24.0;
const WHEEL_STEP: f32 = 48.0;

/// Menu tags of a pop-up are its option indices.
const MENU_OWNER: u32 = 0x5E77;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Appearance,
    Dock,
    MenuBar,
    Corners,
    Finder,
    Notifications,
    Updates,
    About,
}

pub const PAGES: [Page; 8] = [
    Page::Appearance,
    Page::Dock,
    Page::MenuBar,
    Page::Corners,
    Page::Finder,
    Page::Notifications,
    Page::Updates,
    Page::About,
];

/// A sidebar gap goes before these.
const fn starts_group(p: Page) -> bool {
    matches!(p, Page::Finder | Page::Updates)
}

impl Page {
    fn title(self, s: &SettingsStrings) -> &'static str {
        match self {
            Page::Appearance => s.appearance,
            Page::Dock => s.dock,
            Page::MenuBar => s.menu_bar,
            Page::Corners => s.corners,
            Page::Finder => s.finder,
            Page::Notifications => s.notifications,
            Page::Updates => s.updates,
            Page::About => s.about,
        }
    }

    fn tile(self) -> Color {
        match self {
            Page::Appearance => rgba(52, 52, 56, 1.0),
            Page::Dock => rgba(72, 72, 78, 1.0),
            Page::MenuBar => rgba(110, 110, 118, 1.0),
            Page::Corners => rgba(88, 86, 214, 1.0),
            Page::Finder => rgba(30, 144, 255, 1.0),
            Page::Notifications => rgba(255, 69, 58, 1.0),
            Page::Updates => rgba(142, 142, 147, 1.0),
            Page::About => rgba(0, 122, 255, 1.0),
        }
    }
}

/// The settings as `key = value` text, normalized by the host.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Values(BTreeMap<String, String>);

impl Values {
    pub fn parse(text: &str) -> Self {
        Self(
            text.lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).map_or("", String::as_str)
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.0.insert(key.to_string(), value.into());
    }

    pub fn on(&self, key: &str) -> bool {
        self.get(key) == "true"
    }

    fn number(&self, key: &str, min: f32, max: f32) -> f32 {
        self.get(key).parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(min).clamp(min, max)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    WindowsSettings,
    SettingsFile,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Event {
    Change { key: &'static str, value: String },
    Run(Command),
    Close,
    Minimize,
    Zoom,
}

type Choices = Vec<(&'static str, &'static str)>;

#[derive(Clone, PartialEq, Debug)]
pub enum Control {
    Switch,
    Segmented(Choices),
    Popup(Choices),
    Slider { min: f32, max: f32 },
    Button(Command),
    Info(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    /// The settings.txt key; None for About's rows.
    pub key: Option<&'static str>,
    pub label: &'static str,
    pub note: &'static str,
    pub control: Control,
    pub enabled: bool,
}

pub struct Group {
    pub title: Option<&'static str>,
    pub rows: Vec<Row>,
}

fn switch(key: &'static str, label: &'static str, note: &'static str) -> Row {
    Row { key: Some(key), label, note, control: Control::Switch, enabled: true }
}

/// The rows of a page. `version` is shown in About.
pub fn groups(page: Page, v: &Values, s: &SettingsStrings, version: &str) -> Vec<Group> {
    let group = |title, rows| Group { title, rows };
    let slider = |key, label, min, max, enabled| Row { key: Some(key), label, note: "", control: Control::Slider { min, max }, enabled };
    match page {
        Page::Appearance => vec![group(
            None,
            vec![Row {
                key: Some("appearance"),
                label: s.theme,
                note: s.theme_note,
                control: Control::Segmented(vec![("auto", s.auto), ("light", s.light), ("dark", s.dark)]),
                enabled: true,
            }],
        )],
        Page::Dock => vec![
            group(
                Some(s.group_dock),
                vec![
                    slider("icon_size", s.icon_size, 24.0, 128.0, true),
                    switch("magnification", s.magnify, s.magnify_note),
                    slider("magnified_size", s.magnified_size, 24.0, 160.0, v.on("magnification")),
                    switch("dock_autohide", s.autohide, s.autohide_note),
                    switch("reserve_dock_space", s.reserve, s.reserve_note),
                    Row {
                        key: Some("minimize_effect"),
                        label: s.minimize_effect,
                        note: "",
                        control: Control::Popup(vec![("genie", s.effect_genie), ("scale", s.effect_scale)]),
                        enabled: true,
                    },
                    switch("minimize_to_app", s.minimize_to_app, s.minimize_to_app_note),
                    switch("apps_in_dock", s.apps_in_dock, s.apps_in_dock_note),
                    switch("animate_opening", s.launch_bounce, s.launch_bounce_note),
                ],
            ),
            group(
                Some(s.group_windows),
                vec![
                    switch("app_switcher", s.switcher, s.switcher_note),
                    switch("mission_control_keys", s.mission, s.mission_note),
                    switch("hide_taskbar", s.taskbar, s.taskbar_note),
                ],
            ),
        ],
        Page::MenuBar => vec![group(
            None,
            vec![
                switch("tray_icons", s.tray, s.tray_note),
                switch("volume_hud", s.volume, s.volume_note),
                switch("show_desktop_button", s.desktop_button, s.desktop_button_note),
            ],
        )],
        Page::Corners => {
            let actions = vec![
                ("none", s.act_none),
                ("mission", s.act_mission),
                ("app_windows", s.act_app_windows),
                ("desktop", s.act_desktop),
                ("lock", s.act_lock),
                ("notifications", s.act_notifications),
            ];
            let corner = |key, label, note| Row { key: Some(key), label, note, control: Control::Popup(actions.clone()), enabled: true };
            vec![group(
                None,
                vec![
                    corner("hot_corner_tl", s.top_left, s.corners_note),
                    corner("hot_corner_tr", s.top_right, ""),
                    corner("hot_corner_bl", s.bottom_left, ""),
                    corner("hot_corner_br", s.bottom_right, ""),
                ],
            )]
        }
        Page::Finder => vec![group(
            None,
            vec![
                Row {
                    key: Some("file_manager"),
                    label: s.folders,
                    note: s.folders_note,
                    control: Control::Popup(vec![("macrust", s.finder), ("explorer", s.explorer)]),
                    enabled: true,
                },
                switch("window_opening", s.window_opening, s.window_opening_note),
            ],
        )],
        Page::Notifications => vec![group(
            None,
            vec![
                switch("banners", s.banners, s.banners_note),
                switch("focus", s.focus, s.focus_note),
                switch("follow_windows_focus", s.follow_windows_focus, s.follow_windows_focus_note),
            ],
        )],
        Page::Updates => vec![group(None, vec![switch("auto_update", s.auto_update, s.auto_update_note)])],
        Page::About => {
            let row = |label, note, control| Row { key: None, label, note, control, enabled: true };
            vec![group(
                None,
                vec![
                    row(s.version, "", Control::Info(version.to_string())),
                    row(s.settings_file, s.settings_file_note, Control::Button(Command::SettingsFile)),
                    row(s.windows_settings, s.windows_settings_note, Control::Button(Command::WindowsSettings)),
                ],
            )]
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// A row placed on the page. Coordinates are window pixels with the scroll
/// applied.
pub struct Placed {
    pub row: Row,
    pub rect: Rect,
    pub control: Rect,
    /// The note, already wrapped.
    note: Vec<String>,
}

struct Card {
    title: Option<(&'static str, f32)>,
    rect: Rect,
    rows: std::ops::Range<usize>,
}

pub struct PageLayout {
    cards: Vec<Card>,
    pub rows: Vec<Placed>,
    /// Height of the whole page, for scrolling.
    height: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    None,
    /// The window is dragged from here.
    Caption,
    Light(usize),
    Page(usize),
    Back,
    Forward,
    /// Control of a row; the segment index for a segmented control.
    Control(usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Sidebar,
    Row(usize),
}

struct Popup {
    menu: PopupMenu,
    row: usize,
    /// Window position of the menu's pixmap.
    at: (f32, f32),
}

pub struct SettingsWindow {
    pub s: &'static SettingsStrings,
    pub values: Values,
    pub version: String,
    pub page: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
    scroll: f32,
    w: f32,
    h: f32,
    scale: f32,
    hover: Hit,
    /// Keyboard focus, drawn only after the keyboard was used.
    focus: Focus,
    keyboard: bool,
    /// Row of the slider being dragged.
    drag: Option<usize>,
    pressed: Hit,
    popup: Option<Popup>,
    pub active: bool,
    pub dirty: bool,
    pub events: Vec<Event>,
}

impl SettingsWindow {
    pub fn new(s: &'static SettingsStrings, values: Values, version: &str) -> Self {
        Self {
            s,
            values,
            version: version.to_string(),
            page: Page::Appearance,
            back: Vec::new(),
            forward: Vec::new(),
            scroll: 0.0,
            w: WINDOW_W,
            h: WINDOW_H,
            scale: 1.0,
            hover: Hit::None,
            focus: Focus::Sidebar,
            keyboard: false,
            drag: None,
            pressed: Hit::None,
            popup: None,
            active: true,
            dirty: true,
            events: Vec::new(),
        }
    }

    pub fn resize(&mut self, w: f32, h: f32, scale: f32) {
        (self.w, self.h, self.scale) = (w, h, scale);
        self.popup = None;
        self.dirty = true;
    }

    /// Fresh values from the file. A slider in the hand keeps its value.
    pub fn set_values(&mut self, mut values: Values) {
        if let Some(key) = self.dragging_key() {
            values.set(key, self.values.get(key));
        }
        if values != self.values {
            self.values = values;
            self.popup = None;
            self.dirty = true;
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn dragging_key(&self) -> Option<&'static str> {
        let i = self.drag?;
        self.layout_plain().get(i)?.key
    }

    fn layout_plain(&self) -> Vec<Row> {
        groups(self.page, &self.values, self.s, &self.version).into_iter().flat_map(|g| g.rows).collect()
    }

    // -- geometry -------------------------------------------------------

    fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn sidebar(&self) -> Rect {
        let i = self.px(INSET);
        Rect::new(i, i, self.px(SIDEBAR_W), (self.h - 2.0 * i).max(0.0))
    }

    pub fn light(&self, i: usize) -> Rect {
        let d = self.px(LIGHT_D);
        Rect::new(self.px(LIGHT_X + LIGHT_PITCH * i as f32), self.px(LIGHT_CY) - d / 2.0, d, d)
    }

    pub fn page_row(&self, i: usize) -> Rect {
        let gaps = PAGES.iter().take(i + 1).filter(|&&p| starts_group(p)).count();
        let y = SB_TOP + SB_ROW * i as f32 + SB_GAP * gaps as f32;
        let sb = self.sidebar();
        Rect::new(sb.x + self.px(9.0), self.px(y + (SB_ROW - SB_PILL) / 2.0), sb.w - self.px(18.0), self.px(SB_PILL))
    }

    /// Where the page is drawn: right of the sidebar, under the toolbar.
    fn viewport(&self) -> Rect {
        let x = self.sidebar().x + self.sidebar().w;
        let y = self.px(TOOLBAR_H);
        Rect::new(x, y, (self.w - x).max(0.0), (self.h - y).max(0.0))
    }

    fn nav(&self) -> Rect {
        Rect::new(self.viewport().x + self.px(9.0), self.px(LIGHT_CY - 17.0), self.px(72.0), self.px(34.0))
    }

    pub fn layout(&self, text: &Text) -> PageLayout {
        let view = self.viewport();
        let cw = (view.w - self.px(2.0 * MARGIN)).clamp(0.0, self.px(CARD_MAX));
        let cx = (view.x + (view.w - cw) / 2.0).round();
        let mut y = view.y + self.px(4.0) - self.scroll;
        let top = y;
        let mut cards = Vec::new();
        let mut rows = Vec::new();
        for (gi, g) in groups(self.page, &self.values, self.s, &self.version).into_iter().enumerate() {
            if gi > 0 {
                y += self.px(GROUP_GAP);
            }
            let title = g.title.map(|t| {
                let at = y + self.px(HEADER_H - 14.0);
                y += self.px(HEADER_H);
                (t, at)
            });
            let card_top = y;
            let first = rows.len();
            for row in g.rows {
                let control_w = self.control_width(&row, text);
                let text_w = (cw - self.px(3.0 * PAD) - control_w).max(self.px(80.0));
                let note = if row.note.is_empty() {
                    Vec::new()
                } else {
                    text.wrap(row.note, self.px(NOTE_FONT), Weight::Regular, text_w, 4)
                };
                let extra = if note.is_empty() { 0.0 } else { note.len() as f32 * NOTE_LINE + 2.0 };
                let h = self.px(ROW_H + extra).round();
                let rect = Rect::new(cx, y, cw, h);
                let ch = self.px(match row.control {
                    Control::Switch => SWITCH_H,
                    Control::Segmented(_) | Control::Popup(_) => SEG_H,
                    Control::Slider { .. } => 20.0,
                    Control::Button(_) => BUTTON_H,
                    Control::Info(_) => ROW_H,
                });
                let control =
                    Rect::new(cx + cw - self.px(PAD) - control_w, (y + (h - ch) / 2.0).round(), control_w, ch.round());
                rows.push(Placed { row, rect, control, note });
                y += h;
            }
            cards.push(Card { title, rect: Rect::new(cx, card_top, cw, y - card_top), rows: first..rows.len() });
        }
        PageLayout { cards, rows, height: y - top + self.px(MARGIN) }
    }

    fn control_width(&self, row: &Row, text: &Text) -> f32 {
        let fs = self.px(FONT);
        let wide = |t: &str| text.measure(t, fs, Weight::Regular);
        match &row.control {
            Control::Switch => self.px(SWITCH_W),
            Control::Segmented(o) => {
                let w = o.iter().map(|c| wide(c.1) + self.px(20.0)).fold(self.px(SEG_W), f32::max);
                w.ceil() * o.len() as f32
            }
            Control::Popup(o) => {
                let w = o.iter().map(|c| wide(c.1)).fold(0.0, f32::max);
                w.ceil() + self.px(8.0 + CHEVRON_D)
            }
            Control::Slider { .. } => self.px(SLIDER_W + VALUE_W),
            Control::Button(_) => wide(self.s.open).ceil() + self.px(24.0),
            Control::Info(t) => wide(t).ceil(),
        }
    }

    fn max_scroll(&self, text: &Text) -> f32 {
        (self.layout(text).height - self.viewport().h).max(0.0)
    }

    /// The slider's groove inside its control box.
    pub fn track(&self, control: Rect) -> Rect {
        let x = control.x + self.px(VALUE_W);
        let h = self.px(4.0);
        Rect::new(x, control.y + (control.h - h) / 2.0, control.x + control.w - x, h)
    }

    pub fn hit(&self, x: f32, y: f32, text: &Text) -> Hit {
        let pad = self.px(3.0);
        for i in 0..3 {
            let r = self.light(i);
            if Rect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, r.h + 2.0 * pad).contains(x, y) {
                return Hit::Light(i);
            }
        }
        if self.sidebar().contains(x, y) {
            if let Some(i) = (0..PAGES.len()).find(|&i| self.page_row(i).contains(x, y)) {
                return Hit::Page(i);
            }
            return if y < self.px(TOOLBAR_H) { Hit::Caption } else { Hit::None };
        }
        if y < self.px(TOOLBAR_H) {
            let nav = self.nav();
            if nav.contains(x, y) {
                return if x < nav.x + nav.w / 2.0 { Hit::Back } else { Hit::Forward };
            }
            return Hit::Caption;
        }
        if !self.viewport().contains(x, y) {
            return Hit::None;
        }
        for (i, p) in self.layout(text).rows.iter().enumerate() {
            if !p.row.enabled {
                continue;
            }
            let c = p.control;
            let grow = Rect::new(c.x - pad, c.y - 2.0 * pad, c.w + 2.0 * pad, c.h + 4.0 * pad);
            match &p.row.control {
                // The whole row flips a switch.
                Control::Switch if p.rect.contains(x, y) => return Hit::Control(i, 0),
                Control::Segmented(o) if grow.contains(x, y) => {
                    let n = o.len().max(1);
                    let seg = ((x - c.x) / (c.w / n as f32)).floor().max(0.0) as usize;
                    return Hit::Control(i, seg.min(n - 1));
                }
                Control::Popup(_) | Control::Button(_) if grow.contains(x, y) => return Hit::Control(i, 0),
                Control::Slider { .. } if grow.contains(x, y) && x >= self.track(c).x - self.px(10.0) => {
                    return Hit::Control(i, 0);
                }
                _ => {}
            }
        }
        Hit::None
    }

    // -- changes --------------------------------------------------------

    fn change(&mut self, key: &'static str, value: String) {
        if self.values.get(key) != value {
            self.values.set(key, value.clone());
            self.events.push(Event::Change { key, value });
            self.dirty = true;
        }
    }

    pub fn show_page(&mut self, page: Page) {
        if page != self.page {
            self.back.push(self.page);
            self.forward.clear();
            self.enter(page);
        }
    }

    fn enter(&mut self, page: Page) {
        self.page = page;
        self.scroll = 0.0;
        self.popup = None;
        self.drag = None;
        self.focus = Focus::Sidebar;
        self.dirty = true;
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.forward.push(self.page);
            self.enter(p);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            self.back.push(self.page);
            self.enter(p);
        }
    }

    fn slide(&mut self, row: usize, x: f32, text: &Text) {
        let layout = self.layout(text);
        let Some(p) = layout.rows.get(row) else { return };
        let (Some(key), Control::Slider { min, max }) = (p.row.key, &p.row.control) else { return };
        let t = self.track(p.control);
        let knob = self.px(20.0);
        let f = ((x - t.x - knob / 2.0) / (t.w - knob).max(1.0)).clamp(0.0, 1.0);
        let v = (min + f * (max - min)).round();
        self.change(key, format!("{v}"));
    }

    fn activate(&mut self, row: usize, segment: usize, ctx: &Ctx) {
        let layout = self.layout(&ctx.text);
        let Some(p) = layout.rows.get(row) else { return };
        if !p.row.enabled {
            return;
        }
        match (&p.row.control, p.row.key) {
            (Control::Switch, Some(key)) => {
                let on = !self.values.on(key);
                self.change(key, on.to_string());
            }
            (Control::Segmented(o), Some(key)) => {
                if let Some(c) = o.get(segment) {
                    self.change(key, c.0.to_string());
                }
            }
            (Control::Popup(o), Some(key)) => self.open_popup(row, p.control, o, self.values.get(key).to_string(), ctx),
            (Control::Button(c), _) => self.events.push(Event::Run(*c)),
            _ => {}
        }
        self.dirty = true;
    }

    fn open_popup(&mut self, row: usize, control: Rect, options: &Choices, current: String, ctx: &Ctx) {
        let entries: Vec<MenuEntry> =
            options.iter().enumerate().map(|(i, c)| MenuEntry::item(c.1, i as u32).checked(c.0 == current)).collect();
        let mut menu = PopupMenu::new(entries, MENU_OWNER, self.scale, ctx);
        menu.limit_height(self.h - self.px(16.0));
        let (bw, bh) = menu.body_size();
        let (ox, oy) = menu.body_offset();
        let selected = options.iter().position(|c| c.0 == current).unwrap_or(0) as f32;
        // As on a Mac, the current choice opens over the button.
        let x = (control.x + control.w - bw).clamp(self.px(8.0), (self.w - bw - self.px(8.0)).max(self.px(8.0)));
        let y = (control.center().1 - self.px(5.0 + 11.0 + 22.0 * selected))
            .clamp(self.px(8.0), (self.h - bh - self.px(8.0)).max(self.px(8.0)));
        self.popup = Some(Popup { menu, row, at: ((x - ox as f32).round(), (y - oy as f32).round()) });
        self.dirty = true;
    }

    pub fn menu_open(&self) -> bool {
        self.popup.is_some()
    }

    pub fn animating(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.menu.animating())
    }

    pub fn update(&mut self, dt: f32) {
        let Some(p) = &mut self.popup else { return };
        p.menu.update(dt);
        self.dirty = true;
        self.pump_menu();
    }

    fn pump_menu(&mut self) {
        let Some(p) = &mut self.popup else { return };
        let row = p.row;
        let picks: Vec<u32> = p.menu.events.drain(..).filter_map(|e| if let MenuEvent::Pick(t) = e { Some(t) } else { None }).collect();
        let done = p.menu.finished();
        for t in picks {
            if let Some(r) = self.layout_plain().get(row)
                && let (Control::Popup(o), Some(key)) = (&r.control, r.key)
                && let Some(c) = o.get(t as usize)
            {
                self.change(key, c.0.to_string());
            }
        }
        if done {
            self.popup = None;
            self.dirty = true;
        }
    }

    // -- pointer --------------------------------------------------------

    pub fn mouse_move(&mut self, x: f32, y: f32, text: &Text) {
        if let Some(p) = &mut self.popup {
            p.menu.mouse_move(x - p.at.0, y - p.at.1);
            self.dirty = true;
            return;
        }
        if let Some(row) = self.drag {
            self.slide(row, x, text);
            return;
        }
        let hit = self.hit(x, y, text);
        if hit != self.hover {
            self.hover = hit;
            self.dirty = true;
        }
    }

    pub fn mouse_leave(&mut self) {
        if let Some(p) = &mut self.popup {
            p.menu.mouse_leave();
        }
        self.hover = Hit::None;
        self.dirty = true;
    }

    pub fn mouse_down(&mut self, x: f32, y: f32, ctx: &Ctx) {
        self.keyboard = false;
        self.dirty = true;
        if let Some(p) = &self.popup {
            let (ox, oy) = p.menu.body_offset();
            let (bw, bh) = p.menu.body_size();
            if !Rect::new(p.at.0 + ox as f32, p.at.1 + oy as f32, bw, bh).contains(x, y) {
                self.popup = None;
            }
            return;
        }
        self.pressed = self.hit(x, y, &ctx.text);
        if let Hit::Control(row, _) = self.pressed {
            self.focus = Focus::Row(row);
            if self.layout_plain().get(row).is_some_and(|r| matches!(r.control, Control::Slider { .. })) {
                self.drag = Some(row);
                self.slide(row, x, &ctx.text);
            }
        }
    }

    pub fn mouse_up(&mut self, x: f32, y: f32, ctx: &Ctx) {
        self.dirty = true;
        if let Some(p) = &mut self.popup {
            p.menu.mouse_up(x - p.at.0, y - p.at.1);
            return;
        }
        let pressed = std::mem::replace(&mut self.pressed, Hit::None);
        if self.drag.take().is_some() || pressed != self.hit(x, y, &ctx.text) {
            return;
        }
        match pressed {
            Hit::Light(0) => self.events.push(Event::Close),
            Hit::Light(1) => self.events.push(Event::Minimize),
            Hit::Light(_) => self.events.push(Event::Zoom),
            Hit::Page(i) => {
                if let Some(&p) = PAGES.get(i) {
                    self.show_page(p);
                }
            }
            Hit::Back => self.go_back(),
            Hit::Forward => self.go_forward(),
            Hit::Control(row, seg) => self.activate(row, seg, ctx),
            Hit::None | Hit::Caption => {}
        }
    }

    /// The capture was lost: nothing stays held.
    pub fn cancel(&mut self) {
        self.drag = None;
        self.pressed = Hit::None;
    }

    /// `delta` in wheel units, 120 per notch, positive away from the user.
    pub fn wheel(&mut self, delta: f32, text: &Text) {
        if let Some(p) = &mut self.popup {
            p.menu.wheel(delta);
            self.dirty = true;
            return;
        }
        let v = (self.scroll - delta / 120.0 * self.px(WHEEL_STEP)).clamp(0.0, self.max_scroll(text));
        if v != self.scroll {
            self.scroll = v.round();
            self.hover = Hit::None;
            self.dirty = true;
        }
    }

    // -- keyboard -------------------------------------------------------

    fn focusable(&self) -> Vec<Focus> {
        let rows = self.layout_plain();
        std::iter::once(Focus::Sidebar)
            .chain(rows.iter().enumerate().filter(|(_, r)| r.enabled && !matches!(r.control, Control::Info(_))).map(|(i, _)| Focus::Row(i)))
            .collect()
    }

    fn step_focus(&mut self, by: isize, wrap: bool, text: &Text) {
        let all = self.focusable();
        let n = all.len() as isize;
        let at = all.iter().position(|&f| f == self.focus).unwrap_or(0) as isize;
        let next = if wrap { (at + by).rem_euclid(n) } else { (at + by).clamp(0, n - 1) };
        self.focus = all[next as usize];
        self.reveal(text);
    }

    fn reveal(&mut self, text: &Text) {
        let Focus::Row(i) = self.focus else { return };
        let layout = self.layout(text);
        let Some(p) = layout.rows.get(i) else { return };
        let view = self.viewport();
        let pad = self.px(HEADER_H);
        let mut v = self.scroll;
        if p.rect.y - pad < view.y {
            v -= view.y - (p.rect.y - pad);
        } else if p.rect.y + p.rect.h + pad > view.y + view.h {
            v += p.rect.y + p.rect.h + pad - (view.y + view.h);
        }
        self.scroll = v.clamp(0.0, self.max_scroll(text)).round();
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    /// The host sends Space as `Key::Enter`.
    pub fn key(&mut self, key: Key, mods: Mods, ctx: &Ctx) {
        self.dirty = true;
        if let Some(p) = &mut self.popup {
            if key == Key::Escape || key == Key::Tab {
                self.popup = None;
            } else {
                p.menu.key(key);
                self.pump_menu();
            }
            return;
        }
        self.keyboard = true;
        match key {
            Key::Tab => self.step_focus(if mods.shift { -1 } else { 1 }, true, &ctx.text),
            Key::Left if mods.alt => self.go_back(),
            Key::Right if mods.alt => self.go_forward(),
            Key::Up | Key::Down => {
                let by: isize = if key == Key::Up { -1 } else { 1 };
                if self.focus == Focus::Sidebar {
                    let at = PAGES.iter().position(|&p| p == self.page).unwrap_or(0) as isize;
                    self.show_page(PAGES[(at + by).clamp(0, PAGES.len() as isize - 1) as usize]);
                } else {
                    self.step_focus(by, false, &ctx.text);
                }
            }
            Key::Left | Key::Right => {
                let forward = key == Key::Right;
                let Focus::Row(i) = self.focus else {
                    if forward {
                        self.step_focus(1, false, &ctx.text);
                    }
                    return;
                };
                let Some(r) = self.layout_plain().into_iter().nth(i) else { return };
                let Some(k) = r.key else { return };
                match r.control {
                    Control::Slider { min, max } => {
                        let by = if mods.shift { 8.0 } else { 1.0 };
                        let v = self.values.number(k, min, max).round() + if forward { by } else { -by };
                        self.change(k, format!("{}", v.clamp(min, max)));
                    }
                    Control::Segmented(o) => {
                        let at = o.iter().position(|c| c.0 == self.values.get(k)).unwrap_or(0);
                        let next = if forward { (at + 1).min(o.len() - 1) } else { at.saturating_sub(1) };
                        self.change(k, o[next].0.to_string());
                    }
                    Control::Switch => self.change(k, forward.to_string()),
                    _ => {}
                }
            }
            Key::Enter => {
                if let Focus::Row(i) = self.focus {
                    // Enter on a segmented control moves to the next choice.
                    let seg = self.layout_plain().get(i).map_or(0, |r| match (&r.control, r.key) {
                        (Control::Segmented(o), Some(k)) => {
                            (o.iter().position(|c| c.0 == self.values.get(k)).unwrap_or(0) + 1) % o.len().max(1)
                        }
                        _ => 0,
                    });
                    self.activate(i, seg, ctx);
                }
            }
            Key::Escape => self.focus = Focus::Sidebar,
            _ => {}
        }
    }

    // -- drawing --------------------------------------------------------

    pub fn draw(&mut self, pm: &mut Pixmap, ctx: &Ctx) {
        let p = Pal::new(ctx.theme.dark);
        pm.fill(p.window);
        let layout = self.layout(&ctx.text);
        self.scroll = self.scroll.min((layout.height - self.viewport().h).max(0.0));
        let layout = self.layout(&ctx.text);
        self.draw_page(pm, ctx, &p, &layout);
        self.draw_toolbar(pm, ctx, &p);
        self.draw_sidebar(pm, ctx, &p);
        self.draw_lights(pm, &p);
        if let Some(popup) = &mut self.popup {
            let (w, h) = popup.menu.window_size();
            if let Some(mut sheet) = Pixmap::new(w.max(1) as u32, h.max(1) as u32) {
                // The menu is glass over what the window shows behind it.
                let mut behind = sheet.clone();
                behind.fill(p.window);
                let paint = PixmapPaint::default();
                behind.draw_pixmap(-popup.at.0 as i32, -popup.at.1 as i32, pm.as_ref(), &paint, Transform::identity(), None);
                popup.menu.set_backdrop(&behind);
                popup.menu.draw(&mut sheet, ctx);
                pm.draw_pixmap(popup.at.0 as i32, popup.at.1 as i32, sheet.as_ref(), &paint, Transform::identity(), None);
            }
        }
        self.dirty = false;
    }

    fn draw_sidebar(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal) {
        let s = self.scale;
        let sb = self.sidebar();
        let r = SIDEBAR_R * s;
        ctx.shadow(r, 5.0 * s).draw(pm, sb.x, sb.y + s, sb.w, sb.h, p.shadow);
        rounded(pm, sb, r, p.sidebar);
        stroke(pm, sb, r, p.edge, (0.75 * s).max(0.75));
        let fs = self.px(FONT);
        for (i, &page) in PAGES.iter().enumerate() {
            let row = self.page_row(i);
            let current = page == self.page;
            if current {
                rounded(pm, row, SB_PILL_R * s, if self.active { p.accent } else { p.inactive_pill });
            } else if self.hover == Hit::Page(i) {
                rounded(pm, row, SB_PILL_R * s, p.hover);
            }
            if current && self.keyboard && self.focus == Focus::Sidebar {
                stroke(pm, grow(row, 2.0 * s), (SB_PILL_R + 2.0) * s, fade(p.accent, 0.55), 2.5 * s);
            }
            let cy = row.center().1;
            let d = (SB_TILE * s).round();
            let tile = Rect::new(row.x + self.px(7.0), (cy - d / 2.0).round(), d, d);
            rounded(pm, tile, 5.0 * s, page.tile());
            tile_glyph(pm, page, tile);
            let tx = tile.x + tile.w + self.px(6.0);
            let name = ctx.text.ellipsize(page.title(self.s), fs, Weight::Regular, row.x + row.w - tx - self.px(4.0));
            let color = if current && self.active { rgba(255, 255, 255, 1.0) } else { p.label };
            ctx.text.draw(pm, &name, tx.round(), baseline(&ctx.text, cy, fs), fs, Weight::Regular, color, None);
        }
    }

    fn draw_toolbar(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal) {
        let s = self.scale;
        let view = self.viewport();
        gfx::fill_rect(pm, view.x, 0.0, view.w, view.y, p.window);
        if self.scroll > 0.0 {
            gfx::fill_rect(pm, view.x, view.y - 1.0, view.w, 1.0, p.separator);
        }
        let nav = self.nav();
        rounded(pm, nav, nav.h / 2.0, p.button);
        for (hit, enabled, left) in [(Hit::Back, !self.back.is_empty(), true), (Hit::Forward, !self.forward.is_empty(), false)] {
            let cx = nav.x + nav.w * if left { 0.25 } else { 0.75 };
            let cy = nav.center().1;
            if enabled && self.hover == hit {
                rounded(pm, Rect::new(cx - 16.0 * s, cy - 14.0 * s, 32.0 * s, 28.0 * s), 14.0 * s, p.hover);
            }
            let d = if left { -1.0 } else { 1.0 };
            let color = if enabled { p.label } else { p.tertiary };
            polyline(pm, &[(cx - 3.0 * s * d, cy - 6.0 * s), (cx + 3.0 * s * d, cy), (cx - 3.0 * s * d, cy + 6.0 * s)], color, 1.8 * s);
        }
        gfx::fill_rect(pm, nav.x + nav.w / 2.0, nav.y + 8.0 * s, s.max(1.0), nav.h - 16.0 * s, p.separator);
        let fs = self.px(15.0);
        let x = nav.x + nav.w + self.px(14.0);
        let title = ctx.text.ellipsize(self.page.title(self.s), fs, Weight::Bold, self.w - x - self.px(MARGIN));
        ctx.text.draw(pm, &title, x.round(), baseline(&ctx.text, self.px(LIGHT_CY), fs), fs, Weight::Bold, p.label, None);
    }

    fn draw_lights(&self, pm: &mut Pixmap, p: &Pal) {
        let colors = [rgba(255, 95, 87, 1.0), rgba(254, 188, 46, 1.0), rgba(40, 200, 64, 1.0)];
        let hovered = matches!(self.hover, Hit::Light(_));
        for (i, color) in colors.into_iter().enumerate() {
            let r = self.light(i);
            let fill = if self.active || hovered { color } else { p.light_off };
            let (cx, cy) = r.center();
            if let Some(path) = gfx::circle(cx, cy, r.w / 2.0) {
                gfx::fill(pm, &path, fill);
                if self.active || hovered {
                    gfx::stroke(pm, &path, rgba(0, 0, 0, 0.12), (0.5 * self.scale).max(0.6));
                }
            }
            if hovered {
                light_glyph(pm, i, r.x, r.y, r.w, rgba(0, 0, 0, 0.55));
            }
        }
    }

    fn draw_page(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal, layout: &PageLayout) {
        let s = self.scale;
        let fs = self.px(FONT);
        for card in &layout.cards {
            if let Some((title, cy)) = card.title {
                ctx.text.draw(pm, title, card.rect.x + self.px(PAD), baseline(&ctx.text, cy, fs), fs, Weight::Bold, p.label, None);
            }
            rounded(pm, card.rect, CARD_R * s, p.card);
            stroke(pm, card.rect, CARD_R * s, p.card_edge, s.max(1.0));
            for i in card.rows.clone().skip(1) {
                let r = layout.rows[i].rect;
                gfx::fill_rect(pm, r.x + self.px(PAD), r.y.round(), r.w - self.px(2.0 * PAD), s.max(1.0).floor(), p.separator);
            }
        }
        for (i, placed) in layout.rows.iter().enumerate() {
            self.draw_row(pm, ctx, p, i, placed);
        }
        let view = self.viewport();
        if layout.height > view.h && view.h > 0.0 {
            let len = (view.h * view.h / layout.height).max(self.px(30.0));
            let y = view.y + (view.h - len) * self.scroll / (layout.height - view.h);
            let bar = Rect::new(self.w - self.px(8.0), y + self.px(2.0), self.px(5.0), len - self.px(4.0));
            rounded(pm, bar, bar.w / 2.0, p.scrollbar);
        }
    }

    fn draw_row(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal, i: usize, placed: &Placed) {
        let s = self.scale;
        let fs = self.px(FONT);
        let Placed { row, rect, control, note } = placed;
        let ink = if row.enabled { p.label } else { p.tertiary };
        let x = rect.x + self.px(PAD);
        // The label stays level with the control of a one-line row.
        let block = if note.is_empty() { 0.0 } else { 3.0 + NOTE_LINE * note.len() as f32 };
        let label_cy = rect.center().1 - self.px(block / 2.0);
        let max = (control.x - x - self.px(PAD)).max(0.0);
        let label = ctx.text.ellipsize(row.label, fs, Weight::Regular, max);
        ctx.text.draw(pm, &label, x, baseline(&ctx.text, label_cy, fs), fs, Weight::Regular, ink, None);
        let nf = self.px(NOTE_FONT);
        for (n, line) in note.iter().enumerate() {
            let cy = label_cy + self.px(17.0 + NOTE_LINE * n as f32);
            ctx.text.draw(pm, line, x, baseline(&ctx.text, cy, nf), nf, Weight::Regular, if row.enabled { p.secondary } else { p.tertiary }, None);
        }
        let c = *control;
        let cy = c.center().1;
        let hovered = matches!(self.hover, Hit::Control(r, _) if r == i);
        let value = row.key.map_or("", |k| self.values.get(k));
        match &row.control {
            Control::Switch => {
                let on = value == "true";
                let track = if on { p.accent } else { p.switch_off };
                rounded(pm, c, c.h / 2.0, if row.enabled { track } else { fade(track, 0.45) });
                let (kw, kh) = (self.px(22.0), self.px(13.0));
                let kx = if on { c.x + c.w - kw - self.px(1.5) } else { c.x + self.px(1.5) };
                let knob = Rect::new(kx, c.y + (c.h - kh) / 2.0, kw, kh);
                ctx.shadow(kh / 2.0, 1.5 * s).draw(pm, knob.x, knob.y + 0.5 * s, knob.w, knob.h, rgba(0, 0, 0, 0.14));
                rounded(pm, knob, kh / 2.0, rgba(255, 255, 255, 1.0));
            }
            Control::Segmented(options) => {
                rounded(pm, c, c.h / 2.0, p.button);
                let w = c.w / options.len().max(1) as f32;
                for (n, (v, name)) in options.iter().enumerate() {
                    let seg = Rect::new(c.x + w * n as f32, c.y, w, c.h);
                    let pill = grow(seg, -2.0 * s);
                    if *v == value {
                        ctx.shadow(pill.h / 2.0, 2.0 * s).draw(pm, pill.x, pill.y + s, pill.w, pill.h, rgba(0, 0, 0, 0.14));
                        rounded(pm, pill, pill.h / 2.0, p.chosen);
                    } else if self.hover == Hit::Control(i, n) {
                        rounded(pm, pill, pill.h / 2.0, p.hover);
                    }
                    let tw = ctx.text.measure(name, fs, Weight::Regular);
                    ctx.text.draw(pm, name, seg.x + (w - tw) / 2.0, baseline(&ctx.text, cy, fs), fs, Weight::Regular, p.label, None);
                }
            }
            Control::Popup(options) => {
                let name = options.iter().find(|o| o.0 == value).map_or(value, |o| o.1);
                let disc = self.px(CHEVRON_D);
                let dx = c.x + c.w - disc / 2.0;
                if let Some(path) = gfx::circle(dx, cy, disc / 2.0) {
                    gfx::fill(pm, &path, if hovered { p.button_hover } else { p.button });
                }
                for d in [-1.0f32, 1.0] {
                    let y = cy + d * 2.2 * s;
                    polyline(pm, &[(dx - 3.0 * s, y), (dx, y + d * 2.8 * s), (dx + 3.0 * s, y)], ink, 1.3 * s);
                }
                let tw = ctx.text.measure(name, fs, Weight::Regular);
                ctx.text.draw(pm, name, c.x + c.w - disc - self.px(8.0) - tw, baseline(&ctx.text, cy, fs), fs, Weight::Regular, ink, None);
            }
            Control::Slider { min, max } => {
                let t = self.track(c);
                let v = row.key.map_or(*min, |k| self.values.number(k, *min, *max));
                let f = (v - min) / (max - min).max(1.0);
                let (kw, kh) = (self.px(20.0), self.px(14.0));
                let kx = t.x + (t.w - kw) * f;
                rounded(pm, t, t.h / 2.0, p.switch_off);
                let filled = Rect::new(t.x, t.y, (kx - t.x + kw / 2.0).max(t.h), t.h);
                rounded(pm, filled, t.h / 2.0, if row.enabled { p.accent } else { p.tertiary });
                let knob = Rect::new(kx, cy - kh / 2.0, kw, kh);
                ctx.shadow(kh / 2.0, 2.0 * s).draw(pm, knob.x, knob.y + s, knob.w, knob.h, rgba(0, 0, 0, 0.22));
                rounded(pm, knob, kh / 2.0, if row.enabled { rgba(255, 255, 255, 1.0) } else { rgba(200, 200, 204, 1.0) });
                stroke(pm, knob, kh / 2.0, rgba(0, 0, 0, 0.08), 0.75);
                let number = format!("{} pt", v.round());
                let tw = ctx.text.measure(&number, fs, Weight::Regular);
                ctx.text.draw(pm, &number, t.x - self.px(10.0) - tw, baseline(&ctx.text, cy, fs), fs, Weight::Regular, if row.enabled { p.secondary } else { p.tertiary }, None);
            }
            Control::Button(_) => {
                rounded(pm, c, c.h / 2.0, if hovered { p.button_hover } else { p.button });
                let tw = ctx.text.measure(self.s.open, fs, Weight::Regular);
                ctx.text.draw(pm, self.s.open, c.x + (c.w - tw) / 2.0, baseline(&ctx.text, cy, fs), fs, Weight::Regular, ink, None);
            }
            Control::Info(t) => {
                ctx.text.draw(pm, t, c.x, baseline(&ctx.text, cy, fs), fs, Weight::Regular, p.secondary, None);
            }
        }
        if self.keyboard && self.focus == Focus::Row(i) {
            stroke(pm, grow(c, 3.0 * s), (c.h / 2.0).min(10.0 * s) + 3.0 * s, fade(p.accent, 0.55), 2.5 * s);
        }
    }
}

struct Pal {
    window: Color,
    sidebar: Color,
    edge: Color,
    shadow: Color,
    card: Color,
    card_edge: Color,
    separator: Color,
    label: Color,
    secondary: Color,
    tertiary: Color,
    accent: Color,
    hover: Color,
    inactive_pill: Color,
    switch_off: Color,
    button: Color,
    button_hover: Color,
    chosen: Color,
    light_off: Color,
    scrollbar: Color,
}

impl Pal {
    fn new(dark: bool) -> Self {
        let theme = crate::theme::Theme { dark };
        let ink = |a| if dark { rgba(255, 255, 255, a) } else { rgba(0, 0, 0, a) };
        Self {
            window: if dark { rgba(30, 30, 32, 1.0) } else { rgba(255, 255, 255, 1.0) },
            sidebar: if dark { rgba(43, 43, 46, 1.0) } else { rgba(236, 236, 237, 1.0) },
            edge: if dark { rgba(255, 255, 255, 0.10) } else { rgba(0, 0, 0, 0.05) },
            shadow: if dark { rgba(0, 0, 0, 0.35) } else { rgba(0, 0, 0, 0.07) },
            card: if dark { rgba(39, 39, 41, 1.0) } else { rgba(250, 250, 250, 1.0) },
            card_edge: ink(if dark { 0.07 } else { 0.035 }),
            separator: ink(if dark { 0.09 } else { 0.07 }),
            label: theme.label(),
            secondary: theme.secondary(),
            tertiary: theme.tertiary(),
            accent: theme.accent(),
            hover: ink(0.05),
            inactive_pill: ink(if dark { 0.12 } else { 0.09 }),
            switch_off: if dark { rgba(74, 74, 78, 1.0) } else { rgba(227, 227, 227, 1.0) },
            button: ink(if dark { 0.10 } else { 0.07 }),
            button_hover: ink(if dark { 0.16 } else { 0.11 }),
            chosen: if dark { rgba(108, 108, 112, 1.0) } else { rgba(255, 255, 255, 1.0) },
            light_off: ink(if dark { 0.18 } else { 0.13 }),
            scrollbar: ink(0.28),
        }
    }
}

fn baseline(text: &Text, cy: f32, size: f32) -> f32 {
    (cy + text.cap_height(size) / 2.0).round()
}

fn grow(r: Rect, by: f32) -> Rect {
    Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by)
}

fn rounded(pm: &mut Pixmap, r: Rect, radius: f32, color: Color) {
    if let Some(p) = gfx::surface(r.x, r.y, r.w, r.h, radius) {
        gfx::fill(pm, &p, color);
    }
}

fn stroke(pm: &mut Pixmap, r: Rect, radius: f32, color: Color, width: f32) {
    let h = width / 2.0;
    if let Some(p) = gfx::surface(r.x + h, r.y + h, r.w - width, r.h - width, radius - h) {
        gfx::stroke(pm, &p, color, width);
    }
}

fn polyline(pm: &mut Pixmap, pts: &[(f32, f32)], color: Color, width: f32) {
    let mut b = tiny_skia::PathBuilder::new();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            b.move_to(x, y);
        } else {
            b.line_to(x, y);
        }
    }
    if let Some(p) = b.finish() {
        gfx::stroke_round(pm, &p, color, width);
    }
}

/// The white mark on a sidebar tile.
fn tile_glyph(pm: &mut Pixmap, page: Page, t: Rect) {
    let u = t.w / 20.0;
    let white = rgba(255, 255, 255, 0.96);
    let at = |x: f32, y: f32| (t.x + x * u, t.y + y * u);
    let line = |pm: &mut Pixmap, pts: &[(f32, f32)]| {
        let p: Vec<_> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        polyline(pm, &p, white, 1.6 * u);
    };
    let dot = |pm: &mut Pixmap, x: f32, y: f32, r: f32| {
        let (cx, cy) = at(x, y);
        if let Some(p) = gfx::circle(cx, cy, r * u) {
            gfx::fill(pm, &p, white);
        }
    };
    let frame = |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32| {
        let (x, y) = at(x, y);
        stroke(pm, Rect::new(x, y, w * u, h * u), 2.5 * u, white, 1.4 * u);
    };
    match page {
        Page::Appearance => {
            let (cx, cy) = at(10.0, 10.0);
            if let Some(p) = gfx::circle(cx, cy, 5.8 * u) {
                gfx::stroke(pm, &p, white, 1.4 * u);
            }
            let k = 0.552 * 5.8 * u;
            let r = 5.8 * u;
            let mut b = tiny_skia::PathBuilder::new();
            b.move_to(cx, cy - r);
            b.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
            b.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
            b.close();
            if let Some(p) = b.finish() {
                gfx::fill(pm, &p, white);
            }
        }
        Page::Dock => {
            frame(pm, 3.5, 4.5, 13.0, 11.0);
            line(pm, &[(7.0, 12.4), (13.0, 12.4)]);
        }
        Page::MenuBar => {
            frame(pm, 3.5, 4.5, 13.0, 11.0);
            line(pm, &[(5.5, 7.6), (14.5, 7.6)]);
        }
        Page::Corners => {
            frame(pm, 4.0, 4.0, 12.0, 12.0);
            for (x, y) in [(4.5, 4.5), (15.5, 4.5), (4.5, 15.5), (15.5, 15.5)] {
                dot(pm, x, y, 2.0);
            }
        }
        Page::Finder => {
            line(pm, &[(3.8, 14.8), (3.8, 5.2), (8.2, 5.2), (10.0, 7.0), (16.2, 7.0), (16.2, 14.8), (3.8, 14.8)]);
        }
        Page::Notifications => {
            line(pm, &[(4.8, 13.4), (6.2, 11.8), (6.2, 8.6), (7.6, 5.8), (10.0, 4.8), (12.4, 5.8), (13.8, 8.6), (13.8, 11.8), (15.2, 13.4), (4.8, 13.4)]);
            dot(pm, 10.0, 15.8, 1.5);
        }
        Page::Updates => {
            let (x, y) = at(10.0, 10.0);
            glyphs::gear(pm, x - 7.0 * u, y - 7.0 * u, 14.0 * u, white);
        }
        Page::About => {
            dot(pm, 10.0, 5.6, 1.5);
            line(pm, &[(10.0, 9.2), (10.0, 15.0)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::Strings;
    use crate::theme::Theme;

    fn ctx() -> Ctx {
        Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::EN)
    }

    fn window(page: Page) -> SettingsWindow {
        let values = Values::parse(
            "# note = x\nappearance = auto\nmagnification = true\nicon_size = 52\nmagnified_size = 72\nhot_corner_tl = none\ndock_autohide = false\n",
        );
        let mut w = SettingsWindow::new(&SettingsStrings::EN, values, "1.0");
        w.resize(WINDOW_W, WINDOW_H, 1.0);
        w.show_page(page);
        w
    }

    fn row(w: &SettingsWindow, key: &str) -> usize {
        w.layout_plain().iter().position(|r| r.key == Some(key)).unwrap()
    }

    fn click(w: &mut SettingsWindow, c: &Ctx, (x, y): (f32, f32)) {
        w.mouse_down(x, y, c);
        w.mouse_up(x, y, c);
    }

    fn change(key: &'static str, value: &str) -> Event {
        Event::Change { key, value: value.to_string() }
    }

    #[test]
    fn values_skip_comments() {
        let v = Values::parse("# hot corners: a = b\nk = 1\n  other=two words \n");
        assert_eq!((v.get("k"), v.get("other"), v.get("# hot corners: a")), ("1", "two words", ""));
    }

    #[test]
    fn rows_fit_and_never_overlap_their_controls() {
        let c = ctx();
        for s in [&SettingsStrings::EN, &SettingsStrings::RU] {
            for scale in [1.0, 1.5, 2.0] {
                for (w, h) in [(MIN_W, MIN_H), (WINDOW_W, WINDOW_H), (1400.0, 900.0)] {
                    for page in PAGES {
                        let mut win = window(page);
                        win.s = s;
                        win.resize(w * scale, h * scale, scale);
                        let l = win.layout(&c.text);
                        for p in &l.rows {
                            assert!(p.rect.x >= win.viewport().x && p.rect.x + p.rect.w <= w * scale + 0.5);
                            assert!(p.control.x >= p.rect.x && p.control.x + p.control.w <= p.rect.x + p.rect.w);
                            let label = c.text.measure(p.row.label, FONT * scale, Weight::Regular);
                            assert!(
                                p.rect.x + 10.0 * scale + label <= p.control.x,
                                "{:?} {} at {w}x{h} is cut",
                                page,
                                p.row.label
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sidebar_rows_fit_the_smallest_window() {
        let mut w = window(Page::Appearance);
        w.resize(MIN_W, MIN_H, 1.0);
        let last = w.page_row(PAGES.len() - 1);
        assert!(last.y + last.h <= MIN_H - INSET);
        for i in 0..PAGES.len() {
            let (x, y) = w.page_row(i).center();
            assert_eq!(w.hit(x, y, &ctx().text), Hit::Page(i));
        }
    }

    #[test]
    fn clicks_change_one_key() {
        let c = ctx();
        let mut w = window(Page::Dock);
        let i = row(&w, "dock_autohide");
        let at = w.layout(&c.text).rows[i].control.center();
        click(&mut w, &c, at);
        assert_eq!(std::mem::take(&mut w.events), [change("dock_autohide", "true")]);
        click(&mut w, &c, at);
        assert_eq!(w.events, [change("dock_autohide", "false")]);
    }

    #[test]
    fn segments_and_lights() {
        let c = ctx();
        let mut w = window(Page::Appearance);
        let r = w.layout(&c.text).rows[0].control;
        click(&mut w, &c, (r.x + r.w - 5.0, r.center().1));
        assert_eq!(std::mem::take(&mut w.events), [change("appearance", "dark")]);
        let at = w.light(0).center();
        click(&mut w, &c, at);
        assert_eq!(w.events, [Event::Close]);
    }

    #[test]
    fn a_slider_drags_within_its_range() {
        let c = ctx();
        let mut w = window(Page::Dock);
        let i = row(&w, "icon_size");
        let r = w.layout(&c.text).rows[i].control;
        let t = w.track(r);
        w.mouse_down(t.x + t.w / 2.0, r.center().1, &c);
        w.mouse_move(5000.0, 0.0, &c.text);
        assert_eq!(w.values.get("icon_size"), "128");
        // A reload from the file does not pull the knob out of the hand.
        w.set_values(Values::parse("icon_size = 40\n"));
        assert_eq!(w.values.get("icon_size"), "128");
        w.mouse_move(-5000.0, 0.0, &c.text);
        w.mouse_up(-5000.0, 0.0, &c);
        assert_eq!(w.values.get("icon_size"), "24");
        assert!(!w.dragging());
    }

    #[test]
    fn a_disabled_slider_ignores_input() {
        let c = ctx();
        let mut w = window(Page::Dock);
        w.values.set("magnification", "false");
        let i = row(&w, "magnified_size");
        let at = w.layout(&c.text).rows[i].control.center();
        assert_eq!(w.hit(at.0, at.1, &c.text), Hit::None);
        assert!(!w.focusable().contains(&Focus::Row(i)));
    }

    #[test]
    fn popup_picks_a_value() {
        let c = ctx();
        let mut w = window(Page::Corners);
        let at = w.layout(&c.text).rows[0].control.center();
        click(&mut w, &c, at);
        assert!(w.menu_open());
        w.key(Key::Down, Mods::default(), &c);
        w.key(Key::Down, Mods::default(), &c);
        w.key(Key::Enter, Mods::default(), &c);
        for _ in 0..30 {
            w.update(0.05);
        }
        assert!(!w.menu_open());
        assert_eq!(w.events, [change("hot_corner_tl", "mission")]);
    }

    #[test]
    fn keyboard_walks_pages_and_controls() {
        let c = ctx();
        let none = Mods::default();
        let mut w = window(Page::Appearance);
        w.key(Key::Down, none, &c);
        assert_eq!(w.page, Page::Dock);
        w.key(Key::Tab, none, &c);
        assert_eq!(w.focus(), Focus::Row(0));
        w.key(Key::Right, none, &c);
        assert_eq!(std::mem::take(&mut w.events), [change("icon_size", "53")]);
        w.key(Key::Down, none, &c);
        w.key(Key::Enter, none, &c);
        assert_eq!(w.events, [change("magnification", "false")]);
        w.key(Key::Left, Mods { alt: true, ..none }, &c);
        assert_eq!(w.page, Page::Appearance);
        w.key(Key::Tab, Mods { shift: true, ..none }, &c);
        assert_eq!(w.focus(), Focus::Row(0));
    }

    #[test]
    fn focus_scrolls_the_page() {
        let c = ctx();
        let mut w = window(Page::Dock);
        w.resize(MIN_W, MIN_H, 1.0);
        for _ in 0..20 {
            w.key(Key::Tab, Mods::default(), &c);
            if let Focus::Row(i) = w.focus() {
                let r = w.layout(&c.text).rows[i].rect;
                assert!(r.y >= TOOLBAR_H - 1.0 && r.y + r.h <= MIN_H + 1.0);
            }
        }
        w.wheel(-100_000.0, &c.text);
        let l = w.layout(&c.text);
        let last = l.rows.last().unwrap().rect;
        assert!(last.y + last.h <= MIN_H);
    }

    #[test]
    fn draws_every_page() {
        let c = ctx();
        for page in PAGES {
            let mut w = window(page);
            let mut pm = Pixmap::new(WINDOW_W as u32, WINDOW_H as u32).unwrap();
            w.draw(&mut pm, &c);
            assert!(!w.dirty);
        }
    }
}
