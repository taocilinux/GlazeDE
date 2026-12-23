//! Flyouts of the taskbar's right side: hidden tray icons, network, volume,
//! battery, calendar and the action centre.
//!
//! They are laid out as ordinary elements, so they share the layer cache, the
//! hit test and the popup fade with Start and the menus. Changes go out as
//! [`Control`]s and show at once; the reader's next [`Status`] confirms them.

use super::*;
use crate::status::{Control, Status};
use glaze_common::model::NotificationInfo;
use glaze_shell_core::clock::Weekday;

const WIDTH: i32 = 340;
const ACTIONS_W: i32 = 360;
const PAD: i32 = 12;
const ROW: i32 = 44;
const TILE_H: i32 = 64;
const TILE_GAP: i32 = 4;
const CARD_H: i32 = 86;
const CARD_GAP: i32 = 4;
const DAY_H: i32 = 38;
const SLIDER_INSET: i32 = 8;
/// Wheel travel for one step: a notification, a month or 2% of volume.
const SCROLL_STEP: f64 = 30.0;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

mod ico {
    pub const ETHERNET: &str = "<path d=\"M3 5h18v11H3zM12 16v4M8 20h8\"/>";
    pub const OFFLINE: &str =
        "<path d=\"M2 9a15 15 0 0 1 20 0M5.5 12.5a10 10 0 0 1 13 0M9 16a5 5 0 0 1 6 0M4 3l16 18\"/>";
    pub const MUTED: &str = "<path d=\"M4 9h4l5-4v14l-5-4H4zM17 9.5l5 5M22 9.5l-5 5\"/>";
    pub const SUN: &str = "<circle cx=\"12\" cy=\"12\" r=\"4\"/><path d=\"M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4\"/>";
    pub const BLUETOOTH: &str = "<path d=\"M7 7.5l10 9-5 4.5V3l5 4.5-10 9\"/>";
    pub const MOON: &str = "<path d=\"M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z\"/>";
    pub const CLOSE: &str = "<path d=\"M6 6l12 12M18 6L6 18\"/>";
    pub const UNREAD: &str = "<path fill=\"#f2f2f2\" d=\"M4 4h16v12h-8l-4 4v-4H4z\"/>";
    pub const UP: &str = "<path d=\"M6 15l6-6 6 6\"/>";
    pub const DOWN: &str = "<path d=\"M6 9l6 6 6-6\"/>";
    pub const BATTERY: [&str; 5] = [
        "<path d=\"M3 8h15v8H3zM21 11v2\"/>",
        "<path d=\"M3 8h15v8H3zM21 11v2M6 11v2\"/>",
        "<path d=\"M3 8h15v8H3zM21 11v2M6 11v2M9 11v2\"/>",
        "<path d=\"M3 8h15v8H3zM21 11v2M6 11v2M9 11v2M12 11v2\"/>",
        "<path d=\"M3 8h15v8H3zM21 11v2M6 11v2M9 11v2M12 11v2M15 11v2\"/>",
    ];
    pub const CHARGING: &str = "<path d=\"M3 8h15v8H3zM21 11v2M11 8.5L8 12h5l-3 3.5\"/>";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelKind {
    /// Tray icons of running programs.
    Tray,
    Network,
    Volume,
    Battery,
    Calendar,
    Actions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Hit {
    Background,
    Volume,
    Mute,
    Brightness,
    Wifi,
    Bluetooth,
    DoNotDisturb,
    /// Open Settings on this page.
    Settings(&'static str),
    Tray(usize),
    Note(u32),
    CloseNote(u32),
    ClearNotes,
    PreviousMonth,
    NextMonth,
}

#[derive(Debug, Hash)]
pub(super) enum Widget {
    Text {
        text: String,
        size: u32,
        color: Rgba,
        align: Align,
    },
    /// Icon, title and a second line.
    Info {
        icon: &'static str,
        title: String,
        detail: String,
    },
    Link {
        text: String,
        hover: bool,
    },
    Button {
        icon: &'static str,
        hover: bool,
    },
    Slider {
        value: u32,
        hover: bool,
    },
    Tile {
        icon: &'static str,
        text: &'static str,
        on: bool,
        hover: bool,
    },
    TrayRow {
        icon: Option<String>,
        text: String,
        hover: bool,
    },
    Card {
        app: String,
        time: String,
        summary: String,
        body: String,
        hover: bool,
    },
    Day {
        day: i32,
        this_month: bool,
        today: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Align {
    Left,
    Center,
}

pub(super) fn network_icon(s: &Status) -> &'static str {
    match &s.network {
        Some(l) if l.wireless => super::ico::NETWORK,
        Some(_) => ico::ETHERNET,
        None => ico::OFFLINE,
    }
}

pub(super) fn volume_icon(s: &Status) -> &'static str {
    match s.volume {
        Some((v, muted)) if v > 0 && !muted => super::ico::VOLUME,
        _ => ico::MUTED,
    }
}

pub(super) fn battery_icon((percent, charging): (u32, bool)) -> &'static str {
    if charging {
        ico::CHARGING
    } else {
        ico::BATTERY[(percent.min(100) as usize + 10) / 25]
    }
}

pub(super) fn notify_icon(s: &Status) -> &'static str {
    if s.dnd == Some(true) {
        ico::MOON
    } else if s.unread > 0 {
        ico::UNREAD
    } else {
        super::ico::NOTIFY
    }
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `(year, month)` moved by `offset` months; months count from 1.
fn shift_month((year, month): (i32, i32), offset: i32) -> (i32, i32) {
    let m = year * 12 + month - 1 + offset;
    (m.div_euclid(12), m.rem_euclid(12) + 1)
}

/// Six Monday-first weeks: the day number and whether it is in this month.
fn month_grid(year: i32, month: i32) -> Vec<(i32, bool)> {
    let first = Weekday::from_ymd(year, month, 1);
    let lead = Weekday::ALL.iter().position(|d| *d == first).unwrap_or(0) as i32;
    let (py, pm) = shift_month((year, month), -1);
    let (here, before) = (days_in_month(year, month), days_in_month(py, pm));
    (0..42)
        .map(|i| match i - lead + 1 {
            d if d < 1 => (before + d, false),
            d if d > here => (d - here, false),
            d => (d, true),
        })
        .collect()
}

/// Words of `text` in at most `max_lines` lines, the last one cut with "…".
fn wrap(p: &mut Painter, text: &str, size: f32, width: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let joined = match lines.last() {
            Some(l) => format!("{l} {word}"),
            None => word.to_owned(),
        };
        if lines.is_empty() || p.width(&joined, size) <= width {
            lines.pop();
            lines.push(joined);
        } else if lines.len() < max_lines {
            lines.push(word.to_owned());
        } else {
            lines.pop();
            lines.push(joined);
            break;
        }
    }
    for line in &mut lines {
        *line = ellipsize(p, line, size, width);
    }
    lines
}

fn ellipsize(p: &mut Painter, text: &str, size: f32, width: f32) -> String {
    if p.width(text, size) <= width {
        return text.to_owned();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |n: usize| format!("{}…", text[..ends[n]].trim_end());
    let (mut fits, mut over) = (0, ends.len());
    while over - fits > 1 {
        let mid = (fits + over) / 2;
        if p.width(&cut(mid), size) <= width {
            fits = mid;
        } else {
            over = mid;
        }
    }
    cut(fits)
}

fn sentence(items: &[&str]) -> String {
    items.join(", ")
}

/// Bottom-up or top-down placement of one flyout's elements.
struct Rows<'a> {
    hover: Option<Target>,
    out: &'a mut Vec<Elem>,
}

impl Rows<'_> {
    fn over(&self, hit: Hit) -> bool {
        self.hover == Some(Target::Panel(hit))
    }

    fn put(&mut self, hit: Hit, rect: Rect, widget: Widget) {
        self.out.push(Elem {
            target: Target::Panel(hit),
            group: Group::Panel,
            rect,
            content: Content::Panel(widget),
        });
    }

    fn text(&mut self, rect: Rect, text: impl Into<String>, size: u32, color: Rgba, align: Align) {
        self.put(
            Hit::Background,
            rect,
            Widget::Text {
                text: text.into(),
                size,
                color,
                align,
            },
        );
    }

    fn link(&mut self, rect: Rect, text: &str, hit: Hit) {
        let hover = self.over(hit);
        self.put(
            hit,
            rect,
            Widget::Link {
                text: text.into(),
                hover,
            },
        );
    }

    fn button(&mut self, rect: Rect, icon: &'static str, hit: Hit) {
        let hover = self.over(hit) && hit != Hit::Background;
        self.put(hit, rect, Widget::Button { icon, hover });
    }

    /// Icon, slider and percentage.
    fn level(&mut self, r: Rect, icon: (&'static str, Hit), value: u32, slider: Hit) {
        let hover = self.over(slider);
        self.button(Rect::new(r.x, r.y + 2, 40, 40), icon.0, icon.1);
        self.put(
            slider,
            Rect::new(r.x + 44, r.y, r.w - 88, r.h),
            Widget::Slider { value, hover },
        );
        self.text(
            Rect::new(r.x + r.w - 40, r.y, 40, r.h),
            format!("{value}%"),
            13,
            pal::TEXT,
            Align::Center,
        );
    }
}

impl CoreShell {
    pub fn panel(&self) -> Option<PanelKind> {
        self.panel
    }

    /// Work queued since the last call. Ask after every input event.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.pending)
    }

    /// A new reading. One taken before the latest change here is dropped, so
    /// a slider doesn't jump back while it is dragged. True when shown.
    pub fn set_status(&mut self, status: Status) -> bool {
        if status.ack < self.sent || status == self.status {
            return false;
        }
        let mut status = status;
        // The action centre is on screen, so what it shows has been seen.
        if self.panel == Some(PanelKind::Actions) && status.unread > 0 {
            status.unread = 0;
            self.status = status;
            self.control(Control::MarkRead);
        } else {
            self.status = status;
        }
        self.note_scroll = self
            .note_scroll
            .min(self.status.notifications.len().saturating_sub(1));
        self.dirty = true;
        true
    }

    fn control(&mut self, c: Control) {
        let s = &mut self.status;
        match &c {
            Control::Volume(v) => s.volume = Some((*v, false)),
            Control::Mute(on) => {
                if let Some(v) = &mut s.volume {
                    v.1 = *on;
                }
            }
            Control::Brightness(v) => s.brightness = Some(*v),
            Control::Wifi(on) => s.wifi = Some(*on),
            Control::Bluetooth(on) => s.bluetooth = Some(*on),
            Control::DoNotDisturb(on) => s.dnd = Some(*on),
            Control::Dismiss(None) => s.notifications.clear(),
            Control::Dismiss(Some(id)) | Control::Open(id) => {
                s.notifications.retain(|n| n.id != *id)
            }
            Control::MarkRead => s.unread = 0,
            Control::Tray(_) | Control::Watch(_) => {}
        }
        self.note_scroll = self
            .note_scroll
            .min(self.status.notifications.len().saturating_sub(1));
        self.sent += 1;
        self.pending.push(Action::Control(c));
        self.dirty = true;
    }

    pub(super) fn set_panel(&mut self, panel: Option<PanelKind>) {
        if panel == self.panel {
            return;
        }
        self.slider = None;
        self.month_offset = 0;
        self.note_scroll = 0;
        self.wheel = 0.0;
        if self.panel.is_some() != panel.is_some() {
            self.control(Control::Watch(panel.is_some()));
        }
        self.panel = panel;
        if panel == Some(PanelKind::Actions) && self.status.unread > 0 {
            self.control(Control::MarkRead);
        }
        self.dirty = true;
    }

    /// The flyout a taskbar button opens.
    pub(super) fn panel_of(target: Target) -> Option<PanelKind> {
        match target {
            Target::Tray(kind) => Some(kind),
            Target::Clock => Some(PanelKind::Calendar),
            Target::Notify => Some(PanelKind::Actions),
            _ => None,
        }
    }

    fn panel_height(&self, kind: PanelKind) -> i32 {
        let s = &self.status;
        let rows = match kind {
            PanelKind::Actions => return self.bar_y(),
            PanelKind::Calendar => return 88 + 36 + 26 + 6 * DAY_H + PAD,
            PanelKind::Tray => s.tray.len().max(1) as i32,
            PanelKind::Network => 2 + i32::from(s.wifi.is_some()),
            PanelKind::Volume => 2,
            PanelKind::Battery => 2 + i32::from(s.brightness.is_some()),
        };
        rows * ROW + 2 * PAD
    }

    pub(super) fn layout_panel(&mut self, out: &mut Vec<Elem>, kind: PanelKind) {
        let sw = self.size.0;
        let (w, h) = (
            if kind == PanelKind::Actions {
                ACTIONS_W
            } else {
                WIDTH
            }
            .min(sw),
            self.panel_height(kind).min(self.bar_y()),
        );
        // Not enough room for even one row: a flyout would only cover itself.
        if w < 160 || h < ROW + 2 * PAD {
            self.panel_rect = Rect::default();
            return;
        }
        let anchor = out
            .iter()
            .find(|e| Self::panel_of(e.target) == Some(kind))
            .map_or(sw, |e| e.rect.x + e.rect.w / 2);
        let x = if kind == PanelKind::Actions {
            sw - w
        } else {
            (anchor - w / 2).clamp(0, sw - w)
        };
        let panel = Rect::new(x, self.bar_y() - h, w, h);
        self.panel_rect = panel;
        out.push(Elem {
            target: Target::Panel(Hit::Background),
            group: Group::Panel,
            rect: panel,
            content: Content::StartBg,
        });
        let from = out.len();
        let mut rows = Rows {
            hover: self.hover,
            out,
        };
        let inner = Rect::new(panel.x + PAD, panel.y + PAD, w - 2 * PAD, h - 2 * PAD);
        match kind {
            PanelKind::Actions => self.layout_actions(&mut rows, inner),
            PanelKind::Calendar => self.layout_calendar(&mut rows, inner),
            _ => self.layout_rows(&mut rows, inner, kind),
        }
        // A short screen shows the elements that fit whole.
        let mut i = 0;
        out.retain(|e| {
            i += 1;
            i <= from
                || (e.rect.y > panel.y
                    && e.rect.y + e.rect.h <= panel.y + panel.h
                    && e.rect.x >= panel.x
                    && e.rect.x + e.rect.w <= panel.x + panel.w)
        });
    }

    fn layout_rows(&self, rows: &mut Rows, inner: Rect, kind: PanelKind) {
        let s = &self.status;
        let mut y = inner.y;
        let mut next = || {
            y += ROW;
            Rect::new(inner.x, y - ROW, inner.w, ROW)
        };
        let info = |rows: &mut Rows, r, icon, title: String, detail: String| {
            rows.put(
                Hit::Background,
                r,
                Widget::Info {
                    icon,
                    title,
                    detail,
                },
            )
        };
        match kind {
            PanelKind::Tray => {
                if s.tray.is_empty() {
                    let r = next();
                    rows.text(r, "No background apps", 13, pal::TEXT2, Align::Center);
                }
                for (i, item) in s.tray.iter().enumerate() {
                    let hover = rows.over(Hit::Tray(i));
                    let r = next();
                    rows.put(
                        Hit::Tray(i),
                        r,
                        Widget::TrayRow {
                            icon: item.icon.clone(),
                            text: if item.title.is_empty() {
                                "Unnamed app".into()
                            } else {
                                item.title.clone()
                            },
                            hover,
                        },
                    );
                }
            }
            PanelKind::Network => {
                let (title, detail) = match &s.network {
                    Some(l) => {
                        let medium = if l.wireless { "Wi-Fi" } else { "Ethernet" };
                        match &l.name {
                            Some(n) => (n.clone(), sentence(&[medium, "connected"])),
                            None => (medium.to_owned(), "Connected".to_owned()),
                        }
                    }
                    None => ("Not connected".to_owned(), "No network".to_owned()),
                };
                info(rows, next(), network_icon(s), title, detail);
                if let Some(on) = s.wifi {
                    let r = next();
                    let text = if on {
                        "Turn Wi-Fi off"
                    } else {
                        "Turn Wi-Fi on"
                    };
                    rows.link(r, text, Hit::Wifi);
                }
                rows.link(next(), "Network settings", Hit::Settings("network"));
            }
            PanelKind::Volume => {
                self.volume_row(rows, next());
                rows.link(next(), "Sound settings", Hit::Settings("sound"));
            }
            PanelKind::Battery => {
                if let Some((percent, charging)) = s.battery {
                    info(
                        rows,
                        next(),
                        battery_icon((percent, charging)),
                        format!("{percent}%"),
                        if charging { "Plugged in" } else { "On battery" }.into(),
                    );
                }
                self.brightness_row(rows, &mut next);
                rows.link(next(), "Power settings", Hit::Settings("power"));
            }
            PanelKind::Calendar | PanelKind::Actions => {}
        }
    }

    fn volume_row(&self, rows: &mut Rows, r: Rect) {
        match self.status.volume {
            Some((v, _)) => {
                rows.level(r, (volume_icon(&self.status), Hit::Mute), v, Hit::Volume);
            }
            None => rows.text(r, "No sound device", 13, pal::TEXT2, Align::Center),
        }
    }

    fn brightness_row(&self, rows: &mut Rows, next: &mut impl FnMut() -> Rect) {
        if let Some(v) = self.status.brightness {
            rows.level(next(), (ico::SUN, Hit::Background), v, Hit::Brightness);
        }
    }

    fn layout_actions(&self, rows: &mut Rows, inner: Rect) {
        let s = &self.status;
        // Quick settings sit at the bottom and the notifications fill the rest.
        let mut tiles = Vec::new();
        if let Some(on) = s.wifi {
            tiles.push((super::ico::NETWORK, "Wi-Fi", on, Hit::Wifi));
        }
        if let Some(on) = s.bluetooth {
            tiles.push((ico::BLUETOOTH, "Bluetooth", on, Hit::Bluetooth));
        }
        if let Some(on) = s.dnd {
            tiles.push((ico::MOON, "Quiet", on, Hit::DoNotDisturb));
        }
        tiles.push((super::ico::SETTINGS, "Settings", false, Hit::Settings("")));
        let mut bottom = inner.y + inner.h - TILE_H;
        let tile_w = (inner.w - 3 * TILE_GAP) / 4;
        for (i, (icon, text, on, hit)) in tiles.into_iter().enumerate() {
            let hover = rows.over(hit);
            rows.put(
                hit,
                Rect::new(
                    inner.x + i as i32 * (tile_w + TILE_GAP),
                    bottom,
                    tile_w,
                    TILE_H,
                ),
                Widget::Tile {
                    icon,
                    text,
                    on,
                    hover,
                },
            );
        }
        bottom -= 6;
        let mut up = || {
            bottom -= ROW;
            Rect::new(inner.x, bottom, inner.w, ROW)
        };
        if s.volume.is_some() {
            self.volume_row(rows, up());
        }
        self.brightness_row(rows, &mut up);

        rows.text(
            Rect::new(inner.x + 4, inner.y, inner.w - 104, 32),
            "Notifications",
            15,
            pal::TEXT,
            Align::Left,
        );
        let mut y = inner.y + 40;
        if s.notifications.is_empty() {
            let text = if s.dnd.is_none() {
                "Notifications are not running"
            } else {
                "No new notifications"
            };
            rows.text(
                Rect::new(inner.x, y, inner.w, ROW),
                text,
                13,
                pal::TEXT2,
                Align::Center,
            );
            return;
        }
        rows.link(
            Rect::new(inner.x + inner.w - 80, inner.y, 80, 32),
            "Clear all",
            Hit::ClearNotes,
        );
        for n in s.notifications.iter().rev().skip(self.note_scroll) {
            if y + CARD_H > bottom - 6 {
                break;
            }
            self.card(rows, Rect::new(inner.x, y, inner.w, CARD_H), n);
            y += CARD_H + CARD_GAP;
        }
    }

    fn card(&self, rows: &mut Rows, r: Rect, n: &NotificationInfo) {
        let (open, close) = (Hit::Note(n.id), Hit::CloseNote(n.id));
        let hover = rows.over(open);
        rows.put(
            open,
            r,
            Widget::Card {
                app: n.app_name.clone(),
                time: clock_time(n.received_at_unix),
                summary: n.summary.clone(),
                body: n.body.clone(),
                hover,
            },
        );
        rows.button(
            Rect::new(r.x + r.w - 32, r.y + 4, 28, 28),
            ico::CLOSE,
            close,
        );
    }

    fn layout_calendar(&self, rows: &mut Rows, inner: Rect) {
        let (y0, m0, d0) = self.today;
        let (year, month) = shift_month((y0, m0), self.month_offset);
        let day_name = Weekday::from_ymd(y0, m0, d0).long();
        let month_name = |m: i32| MONTHS[(m - 1).rem_euclid(12) as usize];
        let (x, mut y, w) = (inner.x, inner.y, inner.w);
        rows.text(
            Rect::new(x + 4, y, w - 8, 44),
            self.clock.0.clone(),
            30,
            pal::TEXT,
            Align::Left,
        );
        rows.text(
            Rect::new(x + 4, y + 44, w - 8, 24),
            format!("{day_name}, {d0} {} {y0}", month_name(m0)),
            13,
            pal::ACCENT_TEXT,
            Align::Left,
        );
        y += 76;
        rows.text(
            Rect::new(x + 4, y, w - 80, 36),
            format!("{} {year}", month_name(month)),
            14,
            pal::TEXT,
            Align::Left,
        );
        rows.button(
            Rect::new(x + w - 72, y, 36, 36),
            ico::UP,
            Hit::PreviousMonth,
        );
        rows.button(Rect::new(x + w - 36, y, 36, 36), ico::DOWN, Hit::NextMonth);
        y += 36;
        let cell = w / 7;
        for (i, d) in Weekday::ALL.iter().enumerate() {
            rows.text(
                Rect::new(x + i as i32 * cell, y, cell, 26),
                &d.short()[..2],
                12,
                pal::TEXT2,
                Align::Center,
            );
        }
        y += 26;
        for (i, (day, this_month)) in month_grid(year, month).into_iter().enumerate() {
            let (col, row) = (i as i32 % 7, i as i32 / 7);
            rows.put(
                Hit::Background,
                Rect::new(x + col * cell, y + row * DAY_H, cell, DAY_H),
                Widget::Day {
                    day,
                    this_month,
                    today: this_month && self.month_offset == 0 && day == d0,
                },
            );
        }
    }

    /// Set the level under `x` on the slider being dragged.
    pub(super) fn drag_slider(&mut self, x: f64) -> bool {
        let Some(hit) = self.slider else { return false };
        let Some(r) = self
            .elems
            .iter()
            .find(|e| e.target == Target::Panel(hit))
            .map(|e| e.rect)
        else {
            self.slider = None;
            return false;
        };
        let track = f64::from((r.w - 2 * SLIDER_INSET).max(1));
        let v = ((x - f64::from(r.x + SLIDER_INSET)) / track * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32;
        let c = match hit {
            Hit::Volume if self.status.volume != Some((v, false)) => Control::Volume(v),
            // 0 can turn a laptop's backlight off entirely.
            Hit::Brightness if self.status.brightness != Some(v.max(1)) => {
                Control::Brightness(v.max(1))
            }
            _ => return false,
        };
        self.control(c);
        true
    }

    /// Sliders follow the press; everything else waits for the release.
    pub(super) fn panel_press(&mut self, hit: Hit, x: f64) {
        match hit {
            Hit::Volume | Hit::Brightness => {
                self.slider = Some(hit);
                self.drag_slider(x);
            }
            Hit::Background => {}
            _ => self.pressed_row = Some(Target::Panel(hit)),
        }
    }

    pub(super) fn panel_release(&mut self, hit: Hit) {
        let s = &self.status;
        let c = match hit {
            Hit::Mute => s.volume.map(|(_, muted)| Control::Mute(!muted)),
            Hit::Wifi => s.wifi.map(|on| Control::Wifi(!on)),
            Hit::Bluetooth => s.bluetooth.map(|on| Control::Bluetooth(!on)),
            Hit::DoNotDisturb => s.dnd.map(|on| Control::DoNotDisturb(!on)),
            Hit::ClearNotes => Some(Control::Dismiss(None)),
            Hit::CloseNote(id) => Some(Control::Dismiss(Some(id))),
            Hit::Note(id) => {
                // Only a notification with somewhere to go reacts to a click.
                let opens = s
                    .notifications
                    .iter()
                    .any(|n| n.id == id && n.actions.iter().any(|(k, _)| k == "default"));
                if opens {
                    self.control(Control::Open(id));
                    self.set_panel(None);
                }
                None
            }
            Hit::Tray(i) => {
                let c = s.tray.get(i).map(|t| Control::Tray(t.id.clone()));
                if let Some(c) = c {
                    self.control(c);
                    self.set_panel(None);
                }
                None
            }
            Hit::Settings(page) => {
                self.pending.push(if page.is_empty() {
                    Action::Settings
                } else {
                    Action::Launch(format!("glaze-settings --page {page}"))
                });
                self.set_panel(None);
                None
            }
            Hit::PreviousMonth | Hit::NextMonth => {
                self.move_month(if hit == Hit::NextMonth { 1 } else { -1 });
                None
            }
            Hit::Background | Hit::Volume | Hit::Brightness => None,
        };
        if let Some(c) = c {
            self.control(c);
        }
        self.dirty = true;
    }

    fn move_month(&mut self, by: i32) {
        self.month_offset = (self.month_offset + by).clamp(-1200, 1200);
        self.dirty = true;
    }

    /// The wheel over an open flyout.
    pub(super) fn panel_scroll(&mut self, dy: f64) {
        self.wheel += dy;
        let steps = (self.wheel / SCROLL_STEP).trunc();
        if steps == 0.0 {
            return;
        }
        self.wheel -= steps * SCROLL_STEP;
        let steps = steps.clamp(-50.0, 50.0) as i32;
        match self.panel {
            Some(PanelKind::Calendar) => self.move_month(steps.signum()),
            Some(PanelKind::Volume) => {
                if let Some((v, _)) = self.status.volume {
                    let to = (v as i32 - 2 * steps).clamp(0, 100) as u32;
                    if to != v {
                        self.control(Control::Volume(to));
                    }
                }
            }
            Some(PanelKind::Actions) => {
                let last = self.status.notifications.len().saturating_sub(1) as i32;
                self.note_scroll = (self.note_scroll as i32 + steps).clamp(0, last) as usize;
                self.pressed_row = None;
                self.dirty = true;
            }
            _ => {}
        }
    }

    pub(super) fn draw_widget(&mut self, pm: &mut Pixmap, widget: &Widget, r: Rect) {
        let (w, h) = (r.w as f32, r.h as f32);
        let mid = |size: f32| (h - Painter::line_height(size)) / 2.0;
        match widget {
            Widget::Text {
                text,
                size,
                color,
                align,
            } => {
                let size = *size as f32;
                let text = ellipsize(&mut self.painter, text, size, w);
                let x = match align {
                    Align::Left => 0.0,
                    Align::Center => ((w - self.painter.width(&text, size)) / 2.0).max(0.0),
                };
                self.painter
                    .text(pm, &text, x, mid(size), size, *color, None);
            }
            Widget::Info {
                icon,
                title,
                detail,
            } => {
                if let Some(i) = self.line_icon(icon, 20) {
                    draw::blit(pm, i, 10, (r.h - 20) / 2);
                }
                for (text, y, size, color) in [
                    (title, 4.0, 14.0, pal::TEXT),
                    (detail, 23.0, 12.0, pal::TEXT2),
                ] {
                    let text = ellipsize(&mut self.painter, text, size, w - 52.0);
                    self.painter.text(pm, &text, 44.0, y, size, color, None);
                }
            }
            Widget::Link { text, hover } => {
                let color = if *hover { pal::TEXT2 } else { pal::ACCENT_TEXT };
                self.painter
                    .text(pm, text, 10.0, mid(13.0), 13.0, color, Some(w - 10.0));
            }
            Widget::Button { icon, hover } => {
                if *hover {
                    draw::fill(pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let size = if r.h < 32 { 12 } else { 18 };
                if let Some(i) = self.line_icon(icon, size) {
                    let s = size as i32;
                    draw::blit(pm, i, (r.w - s) / 2, (r.h - s) / 2);
                }
            }
            Widget::Slider { value, hover } => {
                let inset = SLIDER_INSET as f32;
                let track = w - 2.0 * inset;
                let at = inset + track * *value as f32 / 100.0;
                let y = (h / 2.0).floor() - 1.0;
                draw::fill(pm, inset, y, track, 2.0, pal::RUNNING);
                draw::fill(pm, inset, y, at - inset, 2.0, pal::ACCENT);
                let thumb = if *hover { pal::TEXT } else { pal::ACCENT };
                draw::round_fill(pm, at - 4.0, y - 11.0, 8.0, 24.0, 4.0, thumb);
            }
            Widget::Tile {
                icon,
                text,
                on,
                hover,
            } => {
                draw::fill(
                    pm,
                    0.0,
                    0.0,
                    w,
                    h,
                    if *on { pal::ACCENT } else { pal::FIELD },
                );
                if *hover {
                    draw::fill(pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                if let Some(i) = self.line_icon(icon, 18) {
                    draw::blit(pm, i, 8, 9);
                }
                self.painter
                    .text(pm, text, 8.0, h - 24.0, 12.0, pal::TEXT, Some(w - 10.0));
            }
            Widget::TrayRow { icon, text, hover } => {
                if *hover {
                    draw::fill(pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let img = icon
                    .as_deref()
                    .and_then(|n| self.app_icon(n, 20).cloned())
                    .or_else(|| self.line_icon(super::ico::APP, 20).cloned());
                if let Some(img) = img {
                    draw::blit(pm, &img, 10, (r.h - 20) / 2);
                }
                let text = ellipsize(&mut self.painter, text, 13.0, w - 52.0);
                self.painter
                    .text(pm, &text, 44.0, mid(13.0), 13.0, pal::TEXT, None);
            }
            Widget::Card {
                app,
                time,
                summary,
                body,
                hover,
            } => {
                draw::fill(pm, 0.0, 0.0, w, h, pal::FIELD);
                if *hover {
                    draw::fill(pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let p = &mut self.painter;
                let time_w = p.width(time, 11.0);
                let time_x = w - 38.0 - time_w;
                p.text(pm, time, time_x, 10.0, 11.0, pal::TEXT2, None);
                let app = ellipsize(p, app, 11.0, time_x - 20.0);
                p.text(pm, &app, 12.0, 10.0, 11.0, pal::TEXT2, None);
                let summary = ellipsize(p, summary, 13.0, w - 24.0);
                p.text(pm, &summary, 12.0, 28.0, 13.0, pal::TEXT, None);
                for (i, line) in wrap(p, body, 12.0, w - 24.0, 2).iter().enumerate() {
                    let y = 47.0 + i as f32 * 16.0;
                    p.text(pm, line, 12.0, y, 12.0, pal::TEXT2, None);
                }
            }
            Widget::Day {
                day,
                this_month,
                today,
            } => {
                if *today {
                    draw::fill(pm, 2.0, 1.0, w - 4.0, h - 2.0, pal::ACCENT);
                }
                let text = day.to_string();
                let x = ((w - self.painter.width(&text, 13.0)) / 2.0).floor();
                let color = if *this_month { pal::TEXT } else { pal::RUNNING };
                self.painter
                    .text(pm, &text, x, mid(13.0), 13.0, color, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{shell, target_point};
    use super::*;

    fn click(s: &mut CoreShell, t: Target) -> Vec<Action> {
        let (x, y) = target_point(s, t);
        let mut out = s.pointer_press(x, y, PointerButton::Left).actions;
        out.extend(s.pointer_release(Some((x, y))));
        out.extend(s.take_actions());
        out
    }

    fn note(id: u32, default: bool) -> NotificationInfo {
        NotificationInfo {
            id,
            app_name: "Mail".into(),
            summary: format!("Message {id}"),
            body: "A long line of text that has to wrap over more than one line of a card.".into(),
            urgency: Default::default(),
            received_at_unix: 0,
            actions: default
                .then(|| ("default".to_owned(), "Open".to_owned()))
                .into_iter()
                .collect(),
            silent: false,
        }
    }

    fn status() -> Status {
        Status {
            volume: Some((40, false)),
            brightness: Some(70),
            battery: Some((82, false)),
            wifi: Some(true),
            bluetooth: Some(false),
            dnd: Some(false),
            unread: 2,
            notifications: vec![note(1, false), note(2, true)],
            ..Status::default()
        }
    }

    fn with_status() -> CoreShell {
        let mut s = shell();
        assert!(s.set_status(status()));
        s
    }

    #[test]
    fn every_taskbar_button_opens_and_closes_its_flyout() {
        let mut s = with_status();
        for (target, kind) in [
            (Target::Tray(PanelKind::Tray), PanelKind::Tray),
            (Target::Tray(PanelKind::Network), PanelKind::Network),
            (Target::Tray(PanelKind::Volume), PanelKind::Volume),
            (Target::Tray(PanelKind::Battery), PanelKind::Battery),
            (Target::Clock, PanelKind::Calendar),
            (Target::Notify, PanelKind::Actions),
        ] {
            click(&mut s, target);
            assert_eq!(s.panel(), Some(kind));
            s.layers();
            let r = s.panel_rect;
            assert!(r.w > 0 && r.x >= 0 && r.x + r.w <= 1280 && r.y + r.h == 760);
            assert!(s.covers(f64::from(r.x + 5), f64::from(r.y + 5)));
            click(&mut s, target);
            assert_eq!(s.panel(), None);
        }
        // From one flyout straight to another, then Start, then a click outside.
        click(&mut s, Target::Clock);
        click(&mut s, Target::Notify);
        assert_eq!(s.panel(), Some(PanelKind::Actions));
        click(&mut s, Target::Start);
        assert!(s.start_open() && s.panel().is_none());
        click(&mut s, Target::Clock);
        assert!(!s.start_open());
        assert!(s.pointer_press(200.0, 200.0, PointerButton::Left).consumed);
        assert_eq!(s.panel(), None);
        assert!(!s.dismiss());
    }

    #[test]
    fn slider_follows_the_drag_and_ignores_older_readings() {
        let mut s = with_status();
        click(&mut s, Target::Tray(PanelKind::Volume));
        let (x, y) = target_point(&mut s, Target::Panel(Hit::Volume));
        s.pointer_press(x, y, PointerButton::Left);
        assert_eq!(s.status.volume, Some((50, false)));
        // Off the slider's end and off its row, still dragging.
        assert!(s.pointer_motion(x + 500.0, y - 100.0));
        assert_eq!(s.status.volume, Some((100, false)));
        let sent = s.sent;
        assert!(!s.set_status(Status {
            ack: sent - 1,
            ..status()
        }));
        assert_eq!(s.status.volume, Some((100, false)));
        s.pointer_release(Some((x + 500.0, y - 100.0)));
        s.pointer_motion(x, y);
        assert_eq!(s.status.volume, Some((100, false)));
        assert!(s
            .take_actions()
            .contains(&Action::Control(Control::Volume(100))));
        assert!(s.set_status(Status {
            ack: sent,
            ..status()
        }));
        assert_eq!(s.status.volume, Some((40, false)));
    }

    #[test]
    fn action_centre_clears_the_badge_and_manages_notifications() {
        let mut s = with_status();
        let opened = click(&mut s, Target::Notify);
        assert!(opened.contains(&Action::Control(Control::Watch(true))));
        assert!(opened.contains(&Action::Control(Control::MarkRead)));
        assert_eq!(s.status.unread, 0);

        assert!(click(&mut s, Target::Panel(Hit::Note(1))).is_empty());
        assert_eq!(
            click(&mut s, Target::Panel(Hit::CloseNote(1))),
            [Action::Control(Control::Dismiss(Some(1)))]
        );
        assert_eq!(s.status.notifications.len(), 1);
        assert_eq!(
            click(&mut s, Target::Panel(Hit::DoNotDisturb)),
            [Action::Control(Control::DoNotDisturb(true))]
        );
        let open = click(&mut s, Target::Panel(Hit::Note(2)));
        assert_eq!(open[0], Action::Control(Control::Open(2)));
        assert_eq!(s.panel(), None);
    }

    #[test]
    fn settings_links_open_their_page() {
        let mut s = with_status();
        click(&mut s, Target::Tray(PanelKind::Network));
        let out = click(&mut s, Target::Panel(Hit::Settings("network")));
        assert!(out.contains(&Action::Launch("glaze-settings --page network".into())));
        assert_eq!(s.panel(), None);
    }

    #[test]
    fn small_outputs_keep_elements_inside_the_flyout() {
        let mut s = with_status();
        for size in [(1280, 800), (640, 360), (320, 200), (100, 90), (3, 3)] {
            for kind in [PanelKind::Calendar, PanelKind::Actions, PanelKind::Battery] {
                s.set_size(size.0, size.1);
                s.set_panel(None);
                s.set_panel(Some(kind));
                s.layers();
                let p = s.panel_rect;
                for e in s.elems.iter().filter(|e| e.group == Group::Panel) {
                    assert!(e.rect.w > 0 && e.rect.h > 0);
                    assert!(e.rect.x >= p.x && e.rect.x + e.rect.w <= p.x + p.w);
                    assert!(e.rect.y >= p.y && e.rect.y + e.rect.h <= p.y + p.h);
                }
            }
        }
    }

    #[test]
    fn month_grids_start_on_monday() {
        // December 2026 starts on a Tuesday.
        let g = month_grid(2026, 12);
        assert_eq!(g[..3], [(30, false), (1, true), (2, true)]);
        assert_eq!(g[31..33], [(31, true), (1, false)]);
        assert_eq!(month_grid(2024, 2).iter().filter(|d| d.1).count(), 29);
        assert_eq!(shift_month((2026, 12), 1), (2027, 1));
        assert_eq!(shift_month((2026, 1), -1), (2025, 12));
    }

    #[test]
    fn long_text_is_cut_to_its_width() {
        let mut p = Painter::new();
        let text = "wide words that never fit in here";
        let lines = wrap(&mut p, text, 12.0, 60.0, 2);
        assert!(lines.len() <= 2);
        for l in &lines {
            assert!(p.width(l, 12.0) <= 60.0 || p.width("…", 12.0) > 60.0, "{l}");
        }
        assert!(wrap(&mut p, "", 12.0, 60.0, 2).is_empty());
    }
}
