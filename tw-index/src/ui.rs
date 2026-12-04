use crate::cjk::Bitmap;
use crate::config::{AppConfig, Location};
use crate::fetcher::{Quote, Stock, Update};
use crate::render::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Minimize,
    Gear,
    Close,
    SettingsClose,
    Loc(Location),
    Scale(i32),
    Remove(usize),
    Input,
    Add,
}

/// What the main window shows; merged from fetch rounds.
#[derive(Default)]
pub struct Board {
    pub taiex: Quote,
    pub txf: Quote,
    pub txf_night: bool,
    pub stocks: Vec<Stock>,
    pub updated: Option<String>,
    pub error: bool,
    /// Inside a session we poll for
    pub live: bool,
}

impl Board {
    pub fn apply(&mut self, up: Update, at: String) {
        if let Some(q) = up.taiex {
            self.taiex = q;
        }
        if let Some(s) = up.stocks {
            self.stocks = s;
        }
        if let Some(q) = up.txf {
            self.txf = q;
            self.txf_night = up.txf_night;
        }
        self.error = up.error.is_some();
        self.updated = Some(at);
    }

    fn stock(&self, code: &str) -> Quote {
        self.stocks
            .iter()
            .find(|s| s.code == code)
            .map(|s| s.quote)
            .unwrap_or_default()
    }

    pub fn name(&self, code: &str) -> Option<&str> {
        self.stocks.iter().find(|s| s.code == code)?.name.as_deref()
    }
}

// ---------------------------------------------------------------- main window

const LABEL_X: i32 = 8;
const COL_LAST: i32 = 104;
/// "(+1234.56)" change vs previous close, right after LAST
const COL_CHG: i32 = 167;
const COL_OPEN: i32 = 217;
const COL_PREV: i32 = 267;
const MAIN_W: i32 = 275;
const ROW_Y0: i32 = 31;
const ROW_H: i32 = 12;

/// Minimized window: "42043.09 (+792.15) +1.92%" with room for a wider change
const COMPACT_W: i32 = 172;
const COMPACT_H: i32 = 19;

pub fn main_size(cfg: &AppConfig) -> (i32, i32) {
    if cfg.compact {
        return (COMPACT_W, COMPACT_H);
    }
    let rows = 2 + cfg.codes.len() as i32;
    (MAIN_W, ROW_Y0 + rows * ROW_H + 3)
}

/// Title bar buttons; none when minimized (a click restores instead)
pub fn main_targets(cfg: &AppConfig) -> Vec<(Target, Rect)> {
    if cfg.compact {
        return Vec::new();
    }
    vec![
        (Target::Minimize, Rect::new(MAIN_W - 46, 2, 13, 13)),
        (Target::Gear, Rect::new(MAIN_W - 31, 2, 13, 13)),
        (Target::Close, Rect::new(MAIN_W - 16, 2, 13, 13)),
    ]
}

/// Index into `cfg.codes` of the stock row under the pointer (logical coordinates).
pub fn stock_row_at(cfg: &AppConfig, x: i32, y: i32) -> Option<usize> {
    if cfg.compact || !(0..COL_PREV).contains(&x) || y < ROW_Y0 - 2 {
        return None;
    }
    let row = ((y - (ROW_Y0 - 2)) / ROW_H) as usize;
    row.checked_sub(2).filter(|&i| i < cfg.codes.len())
}

/// Stock name tooltip under row `index` (above it for the last row), so the
/// hovered row's own numbers stay visible.
fn draw_name_tooltip(fb: &mut Framebuffer, index: usize, name: &Bitmap) {
    let s = fb.scale;
    let (w, h) = ((name.w as i32 + s - 1) / s, (name.h as i32 + s - 1) / s);
    let row_y = ROW_Y0 + (index as i32 + 2) * ROW_H;
    let (bx, bw, bh) = (LABEL_X - 3, w + 8, h + 6);
    let below = row_y + CHAR_H + 2;
    let by = if below + bh <= fb.height as i32 / s - 2 {
        below
    } else {
        row_y - bh - 2
    };
    fb.fill_rect(bx, by, bw, bh, Color::rgb(24, 32, 47));
    fb.draw_box(bx, by, bw, bh, TEXT_DIM);
    fb.draw_alpha(bx + 4, by + 3, name, TEXT);
}

fn signed_color(v: Option<f64>) -> Color {
    match v {
        Some(x) if x > 0.0 => UP,
        Some(x) if x < 0.0 => DOWN,
        _ => TEXT,
    }
}

fn fmt_pct(v: Option<f64>) -> String {
    match v {
        Some(x) if x.abs() < 0.005 => "0.00%".into(),
        Some(x) => format!("{x:+.2}%"),
        None => "-".into(),
    }
}

fn fmt_change(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(x) if x.abs() < 0.5 / 10f64.powi(decimals as i32) => format!("({:.decimals$})", 0.0),
        Some(x) => format!("({x:+.decimals$})"),
        None => String::new(),
    }
}

fn fmt_last(q: &Quote, decimals: usize) -> String {
    q.last
        .map(|v| format!("{v:.decimals$}"))
        .unwrap_or_else(|| "-".into())
}

fn draw_row(fb: &mut Framebuffer, y: i32, label: &str, tag: Option<(&str, Color)>, q: &Quote, decimals: usize) {
    fb.draw_text(LABEL_X, y, label, TEXT_MUTED);
    if let Some((t, c)) = tag {
        fb.draw_text(LABEL_X + text_width(label) + 3, y, t, c);
    }
    let vs_open = q.pct_vs(q.open);
    let vs_prev = q.pct_vs(q.prev);
    let last = fmt_last(q, decimals);
    // The whole row is red/green by the change vs previous close
    let color = signed_color(vs_prev);
    fb.draw_text_right(COL_LAST, y, &last, color);
    fb.draw_text_right(COL_CHG, y, &fmt_change(q.change(), decimals), color);
    fb.draw_text_right(COL_OPEN, y, &fmt_pct(vs_open), color);
    fb.draw_text_right(COL_PREV, y, &fmt_pct(vs_prev), color);
}

/// `tooltip`: hovered stock row and its rendered name
pub fn draw_main(
    fb: &mut Framebuffer,
    cfg: &AppConfig,
    board: &Board,
    hovered: Option<Target>,
    tooltip: Option<(usize, &Bitmap)>,
) {
    let (w, h) = main_size(cfg);
    fb.resize(w, h, cfg.zoom());
    fb.clear(BG);

    if cfg.compact {
        let q = &board.taiex;
        let vs_prev = q.pct_vs(q.prev);
        let text = format!("{} {} {}", fmt_last(q, 2), fmt_change(q.change(), 2), fmt_pct(vs_prev));
        let color = signed_color(vs_prev);
        fb.draw_text((w - text_width(&text)) / 2, (h - CHAR_H) / 2, &text, color);
        fb.draw_frame(BORDER);
        return;
    }

    // Title bar: name, live dot, last update time, buttons
    fb.draw_text(LABEL_X, 5, "TW", ACCENT);
    fb.fill_rect(LABEL_X + 15, 7, 3, 3, if board.live { DOWN } else { TEXT_DIM });
    let (time, time_color) = match &board.updated {
        Some(t) => (t.as_str(), if board.error { DANGER } else { TEXT_DIM }),
        None => ("LOADING", TEXT_DIM),
    };
    fb.draw_text(LABEL_X + 22, 5, time, time_color);
    if cfg.location == Location::Home {
        fb.draw_text(LABEL_X + 22 + text_width(time) + 6, 5, "H", NIGHT);
    }
    for (t, r) in main_targets(cfg) {
        let hot = hovered == Some(t);
        if hot {
            fb.fill_rect(r.x, r.y, r.w, r.h, HOVER_BG);
        }
        match t {
            Target::Minimize => fb.draw_icon_minimize(r.x + 3, r.y + 3, if hot { TEXT } else { TEXT_MUTED }),
            Target::Gear => fb.draw_icon_gear(r.x + 3, r.y + 3, if hot { TEXT } else { TEXT_MUTED }),
            _ => fb.draw_icon_close(r.x + 3, r.y + 3, if hot { DANGER } else { TEXT_MUTED }),
        }
    }
    fb.hline(4, w - 4, 17, DIVIDER);

    // Column headers
    fb.draw_text_right(COL_LAST, 21, "LAST", TEXT_DIM);
    fb.draw_text_right(COL_OPEN, 21, "OPEN%", TEXT_DIM);
    fb.draw_text_right(COL_PREV, 21, "PREV%", TEXT_DIM);

    let mut y = ROW_Y0;
    draw_row(fb, y, "TAIEX", None, &board.taiex, 2);
    y += ROW_H;
    let tag = board.txf_night.then_some(("N", NIGHT));
    draw_row(fb, y, "TXF", tag, &board.txf, 0);
    for code in &cfg.codes {
        y += ROW_H;
        draw_row(fb, y, code, None, &board.stock(code), 2);
    }
    if let Some((i, name)) = tooltip {
        draw_name_tooltip(fb, i, name);
    }

    fb.draw_frame(BORDER);
}

// ---------------------------------------------------------------- settings window

const SET_W: i32 = 172;
const LIST_Y0: i32 = 72;
const LIST_H: i32 = 13;

fn input_y(cfg: &AppConfig) -> i32 {
    LIST_Y0 + cfg.codes.len() as i32 * LIST_H + 4
}

pub fn settings_size(cfg: &AppConfig) -> (i32, i32) {
    (SET_W, input_y(cfg) + 34)
}

pub fn settings_targets(cfg: &AppConfig) -> Vec<(Target, Rect)> {
    let mut t = vec![
        (Target::SettingsClose, Rect::new(SET_W - 16, 2, 13, 13)),
        (Target::Loc(Location::Home), Rect::new(60, 21, 50, 13)),
        (Target::Loc(Location::Work), Rect::new(114, 21, 50, 13)),
        (Target::Scale(1), Rect::new(60, 38, 50, 13)),
        (Target::Scale(2), Rect::new(114, 38, 50, 13)),
    ];
    for i in 0..cfg.codes.len() {
        let y = LIST_Y0 + i as i32 * LIST_H;
        t.push((Target::Remove(i), Rect::new(SET_W - 24, y, 15, 12)));
    }
    let iy = input_y(cfg);
    t.push((Target::Input, Rect::new(8, iy, 100, 14)));
    t.push((Target::Add, Rect::new(114, iy, 50, 14)));
    t
}

pub struct SettingsView<'a> {
    pub input: &'a str,
    pub message: Option<&'a str>,
    pub focused: bool,
    pub hovered: Option<Target>,
}

pub fn draw_settings(fb: &mut Framebuffer, cfg: &AppConfig, v: &SettingsView) {
    let (w, h) = settings_size(cfg);
    fb.resize(w, h, cfg.zoom());
    fb.clear(PANEL_BG);

    fb.draw_text(8, 5, "SETTINGS", TEXT);
    fb.hline(4, w - 4, 17, DIVIDER);
    fb.draw_text(8, 24, "LOCATION", TEXT_MUTED);
    fb.draw_text(8, 41, "SIZE", TEXT_MUTED);
    fb.hline(4, w - 4, 56, DIVIDER);
    fb.draw_text(8, 61, "STOCKS", TEXT_MUTED);

    for (i, code) in cfg.codes.iter().enumerate() {
        let y = LIST_Y0 + i as i32 * LIST_H;
        if matches!(v.hovered, Some(Target::Remove(j)) if j == i) {
            fb.fill_rect(4, y, w - 8, 12, HOVER_BG);
        }
        fb.draw_text(14, y + 3, code, TEXT);
    }

    for (t, r) in settings_targets(cfg) {
        let hot = v.hovered == Some(t);
        match t {
            Target::SettingsClose => {
                if hot {
                    fb.fill_rect(r.x, r.y, r.w, r.h, HOVER_BG);
                }
                fb.draw_icon_close(r.x + 3, r.y + 3, if hot { DANGER } else { TEXT_MUTED });
            }
            Target::Loc(l) => {
                let label = if l == Location::Home { "HOME" } else { "WORK" };
                fb.draw_button(r, label, cfg.location == l, hot);
            }
            Target::Scale(s) => {
                fb.draw_button(r, if s == 1 { "1X" } else { "1.5X" }, cfg.scale == s, hot);
            }
            Target::Remove(_) => {
                fb.draw_icon_close(r.x + 4, r.y + 2, if hot { DANGER } else { TEXT_DIM });
            }
            Target::Input => {
                fb.fill_rect(r.x, r.y, r.w, r.h, BG);
                fb.draw_box(r.x, r.y, r.w, r.h, if v.focused { ACCENT } else { BORDER });
                let ty = r.y + (r.h - CHAR_H) / 2;
                if v.input.is_empty() && !v.focused {
                    fb.draw_text(r.x + 4, ty, "CODE", TEXT_DIM);
                } else {
                    fb.draw_text(r.x + 4, ty, v.input, TEXT);
                    if v.focused {
                        let cx = r.x + 4 + v.input.len() as i32 * CHAR_W;
                        fb.fill_rect(cx, ty, 1, CHAR_H, ACCENT);
                    }
                }
            }
            Target::Add => fb.draw_button(r, "ADD", false, hot),
            Target::Minimize | Target::Gear | Target::Close => {}
        }
    }

    let (msg, color) = match v.message {
        Some(m) => (m, DANGER),
        None => ("TYPE CODE + ENTER", TEXT_DIM),
    };
    fb.draw_text(8, input_y(cfg) + 21, msg, color);

    fb.draw_frame(BORDER);
}
