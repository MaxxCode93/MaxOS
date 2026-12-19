//! «This PC» (B3/V3b, dec. 175): the drives as cards painted on a canvas (icon, name, policy
//! pill, usage bar, technical line), the same data as Settings -> Storage (`fs::volumes`).
//! A click selects, a double click or Enter opens, a right click asks for a menu.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::places;
use files_core::fmt;
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::fs;
use maxos_ui::*;

/// High bit of the file system kind sent to `fs::format_volume_with`: the user confirmed erasing a
/// protected drive (same value as `FORMAT_ERASE_PROTECTED` in `kernel/src/fs/volumes.rs`).
pub const FORMAT_ERASE_PROTECTED: u8 = 0x80;

/// One drive card.
pub struct Card {
    pub name: String,
    pub dev: String,
    pub fs: &'static str,
    pub bus: &'static str,
    pub size: u64,
    pub free: u64,
    pub policy: u8,
    pub state: u8,
    pub removable: bool,
    pub is_data: bool,
    pub formattable: bool,
    /// The drive's policy is «Protected» (`sda`, any disk MaxOS did not create).
    pub protected: bool,
    pub system_badge: Option<String>,
    pub pill: String,
    pub detail: String,
    /// Where it opens (`/data` or `/<dev>`), empty if not mounted yet.
    pub path: String,
    pub open: bool,
}

impl Card {
    /// «name · size · fs», for the status bar.
    pub fn summary(&self) -> String {
        format!("{} \u{b7} {} \u{b7} {}", self.name, fmt::size(self.size), self.fs)
    }
}

/// What the app must do after an event.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Act {
    None,
    Redraw,
    Open(usize),
    Menu(usize),
    Rename(usize),
}

#[derive(Default)]
pub struct Pc {
    pub cards: Vec<Card>,
    hidden: usize,
    sel: Option<usize>,
    hover: Option<usize>,
    /// Card rectangles of the last draw (canvas pixels).
    rects: Vec<(Rect, usize)>,
    last: Option<usize>,
    last_at: u64,
}

fn policy_text(p: u8) -> String {
    String::from(match p {
        0 => tr("Writable"),
        1 => tr("Read-only"),
        _ => tr("Protected"),
    })
}

/// `s` cut with an ellipsis so it is at most `max` pixels wide.
pub fn fit(role: TextRole, t: &Theme, s: &str, max: i32) -> String {
    if role.measure(t, s) as i32 <= max {
        return String::from(s);
    }
    let mut out = String::from(s);
    while !out.is_empty() {
        out.pop();
        let cand = format!("{out}\u{2026}");
        if role.measure(t, &cand) as i32 <= max {
            return cand;
        }
    }
    String::from("\u{2026}")
}

impl Pc {
    /// Reads the volumes again (`data`: the data disk is attached).
    pub fn reload(&mut self, data: bool) {
        let list = fs::volumes().unwrap_or_default();
        let aliases = places::load_drive_names();
        let mut cards: Vec<Card> = Vec::new();
        self.hidden = 0;
        for v in &list {
            if v.hidden() {
                self.hidden += 1;
                continue;
            }
            let is_data = v.flags & maxos_abi::VolumeInfo::FLAG_DATA != 0;
            // Protected drives (`sda`, any disk MaxOS did not create) can be mounted (always
            // read-only) and formatted too: Files asks twice before it erases one.
            let formattable = !is_data;
            let can_mount = v.state == 1
                && (v.fs == maxos_abi::VolumeInfo::FS_MAXFS
                    || v.fs == maxos_abi::VolumeInfo::FS_FAT32
                    || v.fs == maxos_abi::VolumeInfo::FS_FAT16
                    || v.fs == maxos_abi::VolumeInfo::FS_FAT12
                    || v.fs == maxos_abi::VolumeInfo::FS_EXFAT
                    || v.fs == maxos_abi::VolumeInfo::FS_NTFS
                    || v.fs == maxos_abi::VolumeInfo::FS_EXT);
            let open = (v.state == 0 && (!is_data || data)) || can_mount;
            let name = if let Some(alias) = aliases.get(v.dev_name()) {
                alias.clone()
            } else {
                match (v.label_text(), v.model_text()) {
                    ("", "") if is_data => String::from(tr("Data disk")),
                    ("", "") => String::from(v.dev_name()),
                    ("", model) => String::from(model),
                    (label, _) => String::from(label),
                }
            };
            let (size, free) = (v.size_bytes, v.free_bytes);
            let (bus, fsn) = (v.bus_name(), v.fs_name());
            let size_text = fmt::size(size);
            let mut parts: Vec<String> = Vec::new();
            if v.state == 0 && free != u64::MAX {
                parts.push(tr_fmt(
                    "{0} free of {1}",
                    &[fmt::size(free).as_str(), size_text.as_str()],
                ));
            } else {
                parts.push(size_text.clone());
            }
            if bus != "?" {
                parts.push(String::from(bus));
            }
            if fsn != "?" {
                parts.push(String::from(fsn));
            }
            // `state`: 1 not mounted, 2 unsupported, 3 unformatted.
            match v.state {
                1 => parts.push(String::from(tr("Not mounted"))),
                2 => parts.push(String::from(tr("Unsupported format"))),
                3 => parts.push(String::from(tr("No format"))),
                _ => {}
            }
            cards.push(Card {
                name,
                dev: String::from(v.dev_name()),
                fs: fsn,
                bus,
                size,
                free,
                policy: v.policy,
                state: v.state,
                removable: v.flags & 2 != 0,
                is_data,
                formattable,
                protected: v.policy == maxos_abi::VolumeInfo::POLICY_PROTECTED,
                system_badge: if is_data {
                    Some(String::from(tr("System")))
                } else {
                    None
                },
                pill: policy_text(v.policy),
                detail: parts.join(" \u{b7} "),
                path: if v.state == 0 {
                    if is_data {
                        String::from(maxos_rt::abi::paths::DATA_DIR)
                    } else if maxos_rt::abi::paths::STORAGE_DIR == "/" {
                        format!("/{}", v.dev_name())
                    } else {
                        format!("{}/{}", maxos_rt::abi::paths::STORAGE_DIR, v.dev_name())
                    }
                } else {
                    String::new()
                },
                open,
            });
        }
        // Two drives with the same name: tell them apart by device.
        let names: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
        for c in cards.iter_mut() {
            if names.iter().filter(|n| **n == c.name).count() > 1 {
                c.name = format!("{} ({})", c.name, c.dev);
            }
        }
        // Internal drives first, removable ones after; the system drive leads its group.
        cards.sort_by_key(|c| (c.removable, !c.is_data));
        self.cards = cards;
        self.hover = None;
        self.rects.clear();
        let n = self.cards.len();
        if self.sel.is_none_or(|k| k >= n) {
            self.sel = if n > 0 { Some(0) } else { None };
        }
    }

    /// Status bar text: how many drives and the selected one.
    pub fn status(&self) -> String {
        let mut s = fmt::count(self.cards.len() as u64, tr("drive"), tr("drives"));
        if let Some(c) = self.sel.and_then(|k| self.cards.get(k)) {
            s.push_str(" \u{b7} ");
            s.push_str(&c.summary());
        }
        s
    }

    fn card_at(&self, p: Point) -> Option<usize> {
        self.rects.iter().find(|(r, _)| r.contains(p)).map(|(_, i)| *i)
    }

    pub fn event(&mut self, e: &CanvasEvent, now: u64) -> Act {
        match e {
            CanvasEvent::Resized(_) => Act::Redraw,
            CanvasEvent::PointerMove { pos, .. } => {
                let h = self.card_at(*pos);
                if h == self.hover {
                    Act::None
                } else {
                    self.hover = h;
                    Act::Redraw
                }
            }
            CanvasEvent::PointerLeave => {
                if self.hover.take().is_some() {
                    Act::Redraw
                } else {
                    Act::None
                }
            }
            CanvasEvent::PointerDown { pos, button, .. } => {
                let k = self.card_at(*pos);
                self.sel = k;
                if matches!(button, MouseButton::Right) {
                    match k {
                        Some(k) => Act::Menu(k),
                        None => Act::Redraw,
                    }
                } else if matches!(button, MouseButton::Left) {
                    match k {
                        Some(k) => {
                            let dbl = self.last == Some(k) && now.saturating_sub(self.last_at) < 500;
                            self.last = Some(k);
                            self.last_at = now;
                            if dbl {
                                self.last = None;
                                Act::Open(k)
                            } else {
                                Act::Redraw
                            }
                        }
                        None => {
                            self.last = None;
                            Act::Redraw
                        }
                    }
                } else {
                    Act::Redraw
                }
            }
            CanvasEvent::KeyDown { key, .. } => {
                let n = self.cards.len();
                match key {
                    Key::Enter => match self.sel {
                        Some(k) => Act::Open(k),
                        None => Act::None,
                    },
                    Key::F(2) => match self.sel {
                        Some(k) => Act::Rename(k),
                        None => Act::None,
                    },
                    Key::Left if n > 0 => {
                        self.sel = Some(self.sel.map_or(0, |k| k.saturating_sub(1)));
                        Act::Redraw
                    }
                    Key::Right if n > 0 => {
                        self.sel = Some(self.sel.map_or(0, |k| (k + 1).min(n - 1)));
                        Act::Redraw
                    }
                    _ => Act::None,
                }
            }
            _ => Act::None,
        }
    }

    pub fn draw(&mut self, d: &mut CanvasDraw<'_>) {
        let t = *d.theme;
        let size = d.size();
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        d.canvas.fill_rect(Rect::new(0, 0, size.w, size.h), t.colors.bg);
        self.rects.clear();
        let m = t.px(24);
        let gap = t.px(12);
        let avail = (size.w - 2 * m).max(t.px(160));
        let cols = ((avail + gap) / (t.px(340) + gap)).max(1);
        let cw = ((avail - gap * (cols - 1)) / cols).min(t.px(520));
        let ch = t.px(70);
        let mut y = t.px(20);

        let title_h = TextRole::Title.line_height(&t);
        let base = TextRole::Title.baseline_in(&t, y, title_h);
        d.text(TextRole::Title, Point::new(m, base), tr("This PC"), t.colors.text);
        y += title_h + t.px(16);

        let small_h = TextRole::Small.line_height(&t);
        if self.cards.is_empty() && self.hidden == 0 {
            let b = TextRole::Small.baseline_in(&t, y, small_h);
            d.text(TextRole::Small, Point::new(m, b), tr("No drives found"), t.colors.text_dim);
            return;
        }
        for removable in [false, true] {
            let idx: Vec<usize> = (0..self.cards.len())
                .filter(|&i| self.cards[i].removable == removable)
                .collect();
            if idx.is_empty() {
                continue;
            }
            let n = format!("{}", idx.len());
            let head = if removable {
                tr_fmt("Removable drives ({0})", &[n.as_str()])
            } else {
                tr_fmt("Internal drives ({0})", &[n.as_str()])
            };
            let hb = TextRole::Small.baseline_in(&t, y, small_h);
            d.text(TextRole::Small, Point::new(m, hb), &head, t.colors.text_dim);
            y += small_h + t.px(8);
            for (k, &i) in idx.iter().enumerate() {
                let k = k as i32;
                let r = Rect::new(m + (k % cols) * (cw + gap), y + (k / cols) * (ch + gap), cw, ch);
                self.paint_card(d, &t, i, r);
                self.rects.push((r, i));
            }
            let rows = (idx.len() as i32 + cols - 1) / cols;
            y += rows * (ch + gap) + t.px(10);
        }
        if self.hidden > 0 {
            let n = format!("{}", self.hidden);
            let text = tr_fmt("Hidden partitions ({0})", &[n.as_str()]);
            let b = TextRole::Small.baseline_in(&t, y, small_h);
            d.text(TextRole::Small, Point::new(m, b), &text, t.colors.text_dim);
        }
    }

    fn paint_card(&self, d: &mut CanvasDraw<'_>, t: &Theme, i: usize, r: Rect) {
        let c = &self.cards[i];
        let sel = self.sel == Some(i);
        let hov = self.hover == Some(i);
        let l = t.line();
        let rad = t.radius_large;
        let (border, fill) = if sel {
            (t.colors.accent, t.colors.accent_soft)
        } else if hov {
            (t.colors.border_strong, t.colors.surface)
        } else {
            (t.colors.border, t.colors.surface)
        };
        d.canvas.fill_rounded_rect(r, rad, border);
        d.canvas
            .fill_rounded_rect(r.inset(l, l), (rad - l as f32).max(0.0), fill);

        // `policy`: 0 read/write, 1 read-only, 2 protected.
        let tone = if c.policy == 2 {
            Tone::Warning
        } else if c.removable {
            Tone::Accent
        } else if c.state == 0 {
            Tone::Success
        } else {
            Tone::Dim
        };
        let tc = tone.color(t);
        let pad = t.px(12);
        let ts = t.px(44);
        let tile = Rect::new(r.x + pad, r.y + (r.h - ts) / 2, ts, ts);
        d.canvas.fill_rounded_rect(tile, t.px(10) as f32, tc.fade(48));
        let icon = if c.policy == 2 { Icon::Lock } else { Icon::Memory };
        d.icons.draw_centered(&mut d.canvas, icon, tile, t.px(24), tc);

        let x0 = tile.x + ts + t.px(12);
        let x1 = r.x + r.w - pad;

        // Row 1: name, optional «System» badge, and policy pill.
        let ph = t.px(18);
        let pw = TextRole::Small.measure(t, &c.pill) as i32 + 2 * t.px(8);
        let row1_y = r.y + t.px(9);
        let row1_h = t.px(22);
        let pill = Rect::new(x1 - pw, row1_y + (row1_h - ph) / 2, pw, ph);
        let ptc = match c.policy {
            0 => Tone::Success,
            1 => Tone::Accent,
            _ => Tone::Warning,
        }
        .color(t);
        d.canvas.fill_rounded_rect(pill, (ph / 2) as f32, ptc.fade(48));
        let pb = TextRole::Small.baseline_in(t, pill.y, pill.h);
        d.text(TextRole::Small, Point::new(pill.x + t.px(8), pb), &c.pill, ptc);

        let mut right_edge = pill.x;
        if let Some(ref badge) = c.system_badge {
            let bw = TextRole::Small.measure(t, badge) as i32 + 2 * t.px(8);
            let gap = t.px(6);
            let bpill = Rect::new(right_edge - gap - bw, pill.y, bw, ph);
            let btc = Tone::Accent.color(t);
            d.canvas.fill_rounded_rect(bpill, (ph / 2) as f32, btc.fade(48));
            let bb = TextRole::Small.baseline_in(t, bpill.y, bpill.h);
            d.text(TextRole::Small, Point::new(bpill.x + t.px(8), bb), badge, btc);
            right_edge = bpill.x;
        }
        let name = fit(TextRole::Heading, t, &c.name, (right_edge - x0 - t.px(8)).max(0));
        let nb = TextRole::Heading.baseline_in(t, row1_y, row1_h);
        d.text(TextRole::Heading, Point::new(x0, nb), &name, t.colors.text);

        // Row 2: usage bar.
        let bh = t.px(6);
        let bw = (x1 - x0).max(0);
        let by = r.y + t.px(38);
        d.canvas
            .fill_rounded_rect(Rect::new(x0, by, bw, bh), (bh / 2) as f32, t.colors.border);
        if c.state == 0 && c.free != u64::MAX && c.size > 0 {
            let used = c.size.saturating_sub(c.free.min(c.size));
            let mut fw = (used as u128 * bw as u128 / c.size as u128) as i32;
            if used > 0 {
                fw = fw.max(bh);
            }
            let low = c.free.saturating_mul(10) < c.size;
            let bc = if low { Tone::Warning.color(t) } else { tc };
            if fw > 0 {
                d.canvas
                    .fill_rounded_rect(Rect::new(x0, by, fw.min(bw), bh), (bh / 2) as f32, bc);
            }
        }

        // Row 3: technical line.
        let row3_y = r.y + t.px(47);
        let row3_h = t.px(16);
        let detail = fit(TextRole::Small, t, &c.detail, bw);
        let db = TextRole::Small.baseline_in(t, row3_y, row3_h);
        d.text(TextRole::Small, Point::new(x0, db), &detail, t.colors.text_dim);
    }
}
