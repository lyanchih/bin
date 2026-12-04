mod cjk;
mod config;
mod fetcher;
mod font;
mod http;
#[allow(dead_code)]
mod json;
mod render;
mod time_util;
mod ui;

use config::{load_config, normalize_code, save_config, AppConfig, Location, MAX_CODES};
use fetcher::{FetchKind, Update};
use render::{Framebuffer, Rect};
use std::sync::mpsc::{channel, Sender};
use std::thread;
use std::time::{Duration, Instant};
use time_util::TpeTime;
use ui::{Board, SettingsView, Target};
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// TWSE asks clients to poll no faster than every 5 s.
const POLL_INTERVAL: Duration = Duration::from_secs(10);

struct Atoms {
    net_wm_state: Atom,
    net_wm_state_above: Atom,
    net_wm_window_type: Atom,
    net_wm_type_utility: Atom,
    motif_wm_hints: Atom,
}

impl Atoms {
    fn new(conn: &RustConnection) -> Res<Self> {
        let get = |name: &[u8]| -> Res<Atom> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        Ok(Self {
            net_wm_state: get(b"_NET_WM_STATE")?,
            net_wm_state_above: get(b"_NET_WM_STATE_ABOVE")?,
            net_wm_window_type: get(b"_NET_WM_WINDOW_TYPE")?,
            net_wm_type_utility: get(b"_NET_WM_WINDOW_TYPE_UTILITY")?,
            motif_wm_hints: get(b"_MOTIF_WM_HINTS")?,
        })
    }
}

/// Borderless, always-on-top, WM-managed window (override-redirect windows are
/// often invisible under GNOME Wayland/XWayland).
fn create_hud_window(
    conn: &RustConnection,
    screen: &Screen,
    atoms: &Atoms,
    title: &str,
    (x, y, w, h): (i32, i32, u32, u32),
) -> Res<(Window, Gcontext)> {
    let win = conn.generate_id()?;
    let aux = CreateWindowAux::new()
        .background_pixel(render::BG.to_x11_pixel())
        .event_mask(
            EventMask::EXPOSURE
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::LEAVE_WINDOW
                | EventMask::KEY_PRESS
                | EventMask::STRUCTURE_NOTIFY,
        );
    conn.create_window(
        24,
        win,
        screen.root,
        x as i16,
        y as i16,
        w as u16,
        h as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &aux,
    )?;

    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"tw-index\0tw-index\0")?;
    // Motif: flags = decorations, decorations = 0
    conn.change_property32(PropMode::REPLACE, win, atoms.motif_wm_hints, atoms.motif_wm_hints, &[2, 0, 0, 0, 0])?;
    conn.change_property32(PropMode::REPLACE, win, atoms.net_wm_window_type, AtomEnum::ATOM, &[atoms.net_wm_type_utility])?;
    conn.change_property32(PropMode::REPLACE, win, atoms.net_wm_state, AtomEnum::ATOM, &[atoms.net_wm_state_above])?;
    // User-specified position so the WM honours our coordinates instead of auto-placing
    let hints = WmSizeHints {
        position: Some((WmSizeHintsSpecification::UserSpecified, x, y)),
        ..Default::default()
    };
    hints.set_normal_hints(conn, win)?;

    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;
    Ok((win, gc))
}

/// Ask the WM to keep a mapped window above others. Mutter ignores the property alone.
fn request_above(conn: &RustConnection, win: Window, root: Window, atoms: &Atoms) -> Res<()> {
    let event = ClientMessageEvent::new(32, win, atoms.net_wm_state, [1, atoms.net_wm_state_above, 0, 0, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )?;
    Ok(())
}

fn monitors(conn: &RustConnection, screen: &Screen) -> Vec<(Rect, bool)> {
    let list: Vec<(Rect, bool)> = conn
        .randr_get_monitors(screen.root, true)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| {
            r.monitors
                .iter()
                .map(|m| (Rect::new(m.x as i32, m.y as i32, m.width as i32, m.height as i32), m.primary))
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        let r = Rect::new(0, 0, screen.width_in_pixels as i32, screen.height_in_pixels as i32);
        vec![(r, true)]
    } else {
        list
    }
}

/// Saved position if it is fully on a monitor, otherwise the centre of the primary monitor.
fn initial_position(conn: &RustConnection, screen: &Screen, saved: Option<(i32, i32)>, w: i32, h: i32) -> (i32, i32) {
    let mons = monitors(conn, screen);
    if let Some((x, y)) = saved {
        let on_screen = mons
            .iter()
            .any(|(m, _)| x >= m.x && y >= m.y && x + w <= m.x + m.w && y + h <= m.y + m.h);
        if on_screen {
            return (x, y);
        }
        println!("[tw-index] Saved position ({x}, {y}) is off-screen; centering");
    }
    let (m, _) = mons.iter().find(|(_, p)| *p).unwrap_or(&mons[0]);
    (m.x + (m.w - w) / 2, m.y + (m.h - h) / 2)
}

fn upload_frame(conn: &RustConnection, win: Window, gc: Gcontext, fb: &mut Framebuffer) -> Res<()> {
    let (width, height) = fb.device_size();
    let pixels = fb.device_pixels();
    // Split into bands so a large window never exceeds the core request size limit.
    let stride = width * 4;
    let rows_per_band = (200_000 / stride.max(1)).max(1);
    let mut data = Vec::with_capacity(rows_per_band * stride);
    for y0 in (0..height).step_by(rows_per_band) {
        let y1 = (y0 + rows_per_band).min(height);
        data.clear();
        for &px in &pixels[y0 * width..y1 * width] {
            data.extend_from_slice(&px.to_ne_bytes());
        }
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            win,
            gc,
            width as u16,
            (y1 - y0) as u16,
            0,
            y0 as i16,
            0,
            24,
            &data,
        )?;
    }
    conn.flush()?;
    Ok(())
}

fn hit(targets: impl IntoIterator<Item = (Target, Rect)>, x: i32, y: i32) -> Option<Target> {
    targets.into_iter().find(|(_, r)| r.contains(x, y)).map(|(t, _)| t)
}

/// keycode -> keysyms (first two levels) for typing stock codes
struct Keymap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
}

impl Keymap {
    fn load(conn: &RustConnection) -> Res<Self> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        Ok(Self {
            min,
            per: r.keysyms_per_keycode as usize,
            syms: r.keysyms,
        })
    }

    fn lookup(&self, code: u8) -> Option<Key> {
        let base = (code.checked_sub(self.min)? as usize) * self.per;
        let levels = self.syms.get(base..base + self.per.min(2))?;
        for &s in levels {
            let key = match s {
                0x30..=0x39 | 0x41..=0x5a => Key::Char(char::from_u32(s)?),
                0x61..=0x7a => Key::Char(char::from_u32(s)?.to_ascii_uppercase()),
                0xffb0..=0xffb9 => Key::Char(char::from_u32(s - 0xffb0 + 0x30)?),
                0xff08 => Key::Backspace,
                0xff0d | 0xff8d => Key::Enter,
                0xff1b => Key::Escape,
                _ => continue,
            };
            return Some(key);
        }
        None
    }
}

struct Settings {
    win: Window,
    gc: Gcontext,
    fb: Framebuffer,
    open: bool,
    input: String,
    message: Option<&'static str>,
    hovered: Option<Target>,
    size: (u32, u32),
}

struct App {
    conn: RustConnection,
    screen_num: usize,
    atoms: Atoms,
    cfg: AppConfig,
    win: Window,
    gc: Gcontext,
    fb: Framebuffer,
    pos: (i32, i32),
    size: (u32, u32),
    hovered: Option<Target>,
    /// Stock row under the pointer, for the name tooltip
    hovered_stock: Option<usize>,
    names: cjk::TextCache,
    board: Board,
    settings: Settings,
    tx: Sender<Update>,
    in_flight: bool,
    last_fetch: Option<Instant>,
    force_fetch: bool,
}

impl App {
    fn screen(&self) -> &Screen {
        &self.conn.setup().roots[self.screen_num]
    }

    fn redraw_main(&mut self) -> Res<()> {
        let px = (12 * self.cfg.zoom().0) as u32;
        let tooltip = self
            .hovered_stock
            .and_then(|i| Some((i, self.board.name(self.cfg.codes.get(i)?)?)))
            .and_then(|(i, name)| Some((i, self.names.get(name, px)?)));
        ui::draw_main(&mut self.fb, &self.cfg, &self.board, self.hovered, tooltip);
        let (w, h) = self.fb.device_size();
        let size = (w as u32, h as u32);
        if size != self.size {
            self.size = size;
            self.conn
                .configure_window(self.win, &ConfigureWindowAux::new().width(size.0).height(size.1))?;
        }
        upload_frame(&self.conn, self.win, self.gc, &mut self.fb)
    }

    fn redraw_settings(&mut self) -> Res<()> {
        if !self.settings.open {
            return Ok(());
        }
        let s = &mut self.settings;
        let view = SettingsView {
            input: &s.input,
            message: s.message,
            focused: true,
            hovered: s.hovered,
        };
        ui::draw_settings(&mut s.fb, &self.cfg, &view);
        let (w, h) = s.fb.device_size();
        let size = (w as u32, h as u32);
        if size != s.size {
            s.size = size;
            self.conn
                .configure_window(s.win, &ConfigureWindowAux::new().width(size.0).height(size.1))?;
        }
        upload_frame(&self.conn, s.win, s.gc, &mut s.fb)
    }

    /// Settings panel goes below the main window, or above it near the screen bottom.
    fn settings_position(&self) -> (i32, i32) {
        let (sw, sh) = ui::settings_size(&self.cfg);
        let (sw, sh) = (self.cfg.to_device(sw), self.cfg.to_device(sh));
        let screen_h = self.screen().height_in_pixels as i32;
        let screen_w = self.screen().width_in_pixels as i32;
        let x = self.pos.0.clamp(0, (screen_w - sw).max(0));
        let below = self.pos.1 + self.size.1 as i32 + 6;
        let y = if below + sh <= screen_h {
            below
        } else {
            (self.pos.1 - sh - 6).max(0)
        };
        (x, y)
    }

    fn toggle_settings(&mut self) -> Res<()> {
        self.settings.open = !self.settings.open;
        if self.settings.open {
            let (x, y) = self.settings_position();
            self.conn
                .configure_window(self.settings.win, &ConfigureWindowAux::new().x(x).y(y))?;
            self.conn.map_window(self.settings.win)?;
            request_above(&self.conn, self.settings.win, self.screen().root, &self.atoms)?;
            self.settings.message = None;
            self.redraw_settings()?;
        } else {
            self.settings.hovered = None;
            self.conn.unmap_window(self.settings.win)?;
            self.conn.flush()?;
        }
        Ok(())
    }

    fn toggle_compact(&mut self) -> Res<()> {
        self.cfg.compact = !self.cfg.compact;
        self.hovered = None;
        self.hovered_stock = None;
        if self.cfg.compact && self.settings.open {
            self.toggle_settings()?;
        }
        self.config_changed()
    }

    fn add_code(&mut self) {
        let msg = match normalize_code(&self.settings.input) {
            None => Some("INVALID CODE"),
            Some(c) if self.cfg.codes.contains(&c) => Some("ALREADY LISTED"),
            Some(_) if self.cfg.codes.len() >= MAX_CODES => Some("LIST FULL"),
            Some(c) => {
                self.cfg.codes.push(c);
                self.settings.input.clear();
                save_config(&self.cfg);
                self.force_fetch = true;
                None
            }
        };
        self.settings.message = msg;
    }

    /// Re-lay out both windows after a config change.
    fn config_changed(&mut self) -> Res<()> {
        save_config(&self.cfg);
        self.redraw_main()?;
        if self.settings.open {
            let (x, y) = self.settings_position();
            self.conn
                .configure_window(self.settings.win, &ConfigureWindowAux::new().x(x).y(y))?;
        }
        self.redraw_settings()
    }

    fn on_settings_click(&mut self, t: Target) -> Res<()> {
        match t {
            Target::SettingsClose => return self.toggle_settings(),
            Target::Loc(l) if l != self.cfg.location => {
                self.cfg.location = l;
                self.force_fetch = true;
            }
            Target::Scale(s) if s != self.cfg.scale => {
                self.cfg.scale = s;
                self.settings.hovered = None;
            }
            Target::Remove(i) if i < self.cfg.codes.len() => {
                self.cfg.codes.remove(i);
                self.settings.hovered = None;
            }
            Target::Add => self.add_code(),
            _ => return self.redraw_settings(),
        }
        self.config_changed()
    }

    fn on_key(&mut self, key: Key) -> Res<()> {
        if !self.settings.open {
            if matches!(key, Key::Char('R')) {
                self.force_fetch = true;
            }
            return Ok(());
        }
        match key {
            Key::Char(c) if self.settings.input.len() < 6 => self.settings.input.push(c),
            Key::Char(_) => {}
            Key::Backspace => {
                self.settings.input.pop();
            }
            Key::Enter => {
                self.add_code();
                return self.config_changed();
            }
            Key::Escape => return self.toggle_settings(),
        }
        self.settings.message = None;
        self.redraw_settings()
    }

    fn schedule_fetch(&mut self) -> Res<()> {
        let now = TpeTime::now();
        let night = self.cfg.location == Location::Home && now.in_night_session();
        let live = now.in_day_session() || night;
        if live != self.board.live {
            self.board.live = live;
            self.redraw_main()?;
        }
        if self.in_flight {
            return Ok(());
        }
        let due = self.last_fetch.map_or(true, |t| t.elapsed() >= POLL_INTERVAL);
        if !(self.force_fetch || (live && due)) {
            return Ok(());
        }
        // Stocks and the index only move in the day; at night just refresh TX.
        let kind = if live && night && !self.force_fetch {
            FetchKind::FuturesOnly
        } else {
            FetchKind::All
        };
        self.force_fetch = false;
        self.in_flight = true;
        self.last_fetch = Some(Instant::now());
        let tx = self.tx.clone();
        let codes = self.cfg.codes.clone();
        thread::spawn(move || {
            let _ = tx.send(fetcher::fetch(kind, &codes, night));
        });
        Ok(())
    }

    fn close(&mut self) {
        self.cfg.pos = Some(self.pos);
        save_config(&self.cfg);
    }
}

fn main() -> Res<()> {
    println!("[tw-index] Starting Taiwan market watcher...");
    let (conn, screen_num) = RustConnection::connect(None)?;
    let atoms = Atoms::new(&conn)?;
    let keymap = Keymap::load(&conn)?;
    let mut cfg = load_config();

    let screen = conn.setup().roots[screen_num].clone();
    let (w, h) = ui::main_size(&cfg);
    let (dw, dh) = (cfg.to_device(w) as u32, cfg.to_device(h) as u32);
    let pos = initial_position(&conn, &screen, cfg.pos, dw as i32, dh as i32);
    cfg.pos = Some(pos);

    let (win, gc) = create_hud_window(&conn, &screen, &atoms, "TW Index", (pos.0, pos.1, dw, dh))?;
    let (set_win, set_gc) = create_hud_window(&conn, &screen, &atoms, "TW Index Settings", (pos.0, pos.1, 100, 100))?;
    conn.map_window(win)?;
    request_above(&conn, win, screen.root, &atoms)?;
    conn.flush()?;

    let (tx, rx) = channel();
    let mut app = App {
        conn,
        screen_num,
        atoms,
        cfg,
        win,
        gc,
        fb: Framebuffer::new(),
        pos,
        size: (dw, dh),
        hovered: None,
        hovered_stock: None,
        names: cjk::TextCache::default(),
        board: Board::default(),
        settings: Settings {
            win: set_win,
            gc: set_gc,
            fb: Framebuffer::new(),
            open: false,
            input: String::new(),
            message: None,
            hovered: None,
            size: (100, 100),
        },
        tx,
        in_flight: false,
        last_fetch: None,
        force_fetch: true,
    };
    app.redraw_main()?;

    let mut drag: Option<((i32, i32), (i32, i32))> = None; // (cursor root, window pos) at press

    'main: loop {
        app.schedule_fetch()?;
        if let Ok(up) = rx.try_recv() {
            app.in_flight = false;
            app.board.apply(up, TpeTime::now().hhmmss());
            app.redraw_main()?;
        }

        while let Some(event) = app.conn.poll_for_event()? {
            let lg = |v: i16| app.cfg.to_logical(v as i32);
            match event {
                Event::Expose(ev) if ev.count == 0 => {
                    if ev.window == app.win {
                        app.redraw_main()?;
                    } else if ev.window == app.settings.win {
                        app.redraw_settings()?;
                    }
                }
                Event::MotionNotify(ev) if ev.event == app.win => {
                    if let Some(((cx, cy), (wx, wy))) = drag {
                        app.pos = (wx + ev.root_x as i32 - cx, wy + ev.root_y as i32 - cy);
                        app.conn
                            .configure_window(app.win, &ConfigureWindowAux::new().x(app.pos.0).y(app.pos.1))?;
                        if app.settings.open {
                            let (x, y) = app.settings_position();
                            app.conn
                                .configure_window(app.settings.win, &ConfigureWindowAux::new().x(x).y(y))?;
                        }
                        app.conn.flush()?;
                    } else {
                        let (x, y) = (lg(ev.event_x), lg(ev.event_y));
                        let t = hit(ui::main_targets(&app.cfg), x, y);
                        let row = ui::stock_row_at(&app.cfg, x, y);
                        if t != app.hovered || row != app.hovered_stock {
                            app.hovered = t;
                            app.hovered_stock = row;
                            app.redraw_main()?;
                        }
                    }
                }
                Event::MotionNotify(ev) if ev.event == app.settings.win => {
                    let t = hit(ui::settings_targets(&app.cfg), lg(ev.event_x), lg(ev.event_y));
                    if t != app.settings.hovered {
                        app.settings.hovered = t;
                        app.redraw_settings()?;
                    }
                }
                Event::LeaveNotify(ev) => {
                    let hovering = app.hovered.is_some() || app.hovered_stock.is_some();
                    if ev.event == app.win && hovering && drag.is_none() {
                        app.hovered = None;
                        app.hovered_stock = None;
                        app.redraw_main()?;
                    } else if ev.event == app.settings.win && app.settings.hovered.is_some() {
                        app.settings.hovered = None;
                        app.redraw_settings()?;
                    }
                }
                Event::ButtonPress(ev) if ev.event == app.win => match ev.detail {
                    1 => match hit(ui::main_targets(&app.cfg), lg(ev.event_x), lg(ev.event_y)) {
                        Some(Target::Close) => {
                            println!("[tw-index] Close clicked");
                            break 'main;
                        }
                        Some(Target::Minimize) => app.toggle_compact()?,
                        Some(Target::Gear) => app.toggle_settings()?,
                        _ => drag = Some(((ev.root_x as i32, ev.root_y as i32), app.pos)),
                    },
                    3 => app.force_fetch = true,
                    _ => {}
                },
                Event::ButtonPress(ev) if ev.event == app.settings.win && ev.detail == 1 => {
                    app.conn
                        .set_input_focus(InputFocus::PARENT, app.settings.win, x11rb::CURRENT_TIME)?;
                    let t = hit(ui::settings_targets(&app.cfg), lg(ev.event_x), lg(ev.event_y));
                    if let Some(t) = t {
                        app.on_settings_click(t)?;
                    }
                }
                Event::ButtonRelease(ev) if ev.event == app.win && ev.detail == 1 => {
                    if let Some((_, start)) = drag.take() {
                        if app.cfg.compact && start == app.pos {
                            // Click without moving restores the full window
                            app.toggle_compact()?;
                        } else {
                            app.cfg.pos = Some(app.pos);
                            save_config(&app.cfg);
                        }
                    }
                }
                Event::KeyPress(ev) => {
                    if let Some(key) = keymap.lookup(ev.detail) {
                        app.on_key(key)?;
                    }
                }
                _ => {}
            }
        }

        thread::sleep(Duration::from_millis(30));
    }

    app.close();
    println!("[tw-index] Exited cleanly.");
    Ok(())
}
