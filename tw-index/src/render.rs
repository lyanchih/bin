use crate::cjk::Bitmap;
use crate::font::get_glyph;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_x11_pixel(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

pub const BG: Color = Color::rgb(12, 16, 23);
pub const PANEL_BG: Color = Color::rgb(14, 18, 27);
pub const BORDER: Color = Color::rgb(38, 48, 66);
pub const DIVIDER: Color = Color::rgb(30, 40, 56);
pub const HOVER_BG: Color = Color::rgb(28, 38, 56);
pub const TEXT: Color = Color::rgb(226, 232, 240);
pub const TEXT_DIM: Color = Color::rgb(100, 116, 139);
pub const TEXT_MUTED: Color = Color::rgb(148, 163, 184);
// Taiwan convention: red = up, green = down
pub const UP: Color = Color::rgb(248, 81, 73);
pub const DOWN: Color = Color::rgb(46, 204, 113);
pub const ACCENT: Color = Color::rgb(96, 165, 250);
pub const NIGHT: Color = Color::rgb(192, 132, 252);
pub const DANGER: Color = Color::rgb(244, 63, 94);

pub const CHAR_W: i32 = 6;
pub const CHAR_H: i32 = 7;

/// Framebuffer addressed in logical pixels; each logical pixel is drawn as
/// `scale`×`scale` internal pixels, then box-filtered down by `down` for the
/// device (fractional zoom such as 4/3 without uneven nearest-neighbor strokes).
pub struct Framebuffer {
    pub pixels: Vec<u32>,
    pub width: usize,
    pub height: usize,
    pub scale: i32,
    down: i32,
    out: Vec<u32>,
}

impl Framebuffer {
    pub fn new() -> Self {
        Self {
            pixels: Vec::new(),
            width: 0,
            height: 0,
            scale: 1,
            down: 1,
            out: Vec::new(),
        }
    }

    /// Resize to a logical size at `(scale, down)` zoom.
    pub fn resize(&mut self, w: i32, h: i32, (scale, down): (i32, i32)) {
        self.scale = scale.max(1);
        self.down = down.max(1);
        self.width = (w * self.scale) as usize;
        self.height = (h * self.scale) as usize;
        self.pixels.resize(self.width * self.height, 0);
    }

    pub fn device_size(&self) -> (usize, usize) {
        let d = self.down as usize;
        (self.width / d, self.height / d)
    }

    /// Device pixels: the internal buffer averaged over `down`×`down` blocks.
    pub fn device_pixels(&mut self) -> &[u32] {
        if self.down == 1 {
            return &self.pixels;
        }
        let d = self.down as usize;
        let (w, h) = self.device_size();
        self.out.resize(w * h, 0);
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 3];
                for sy in 0..d {
                    let row = (y * d + sy) * self.width + x * d;
                    for &px in &self.pixels[row..row + d] {
                        sum[0] += (px >> 16) & 0xff;
                        sum[1] += (px >> 8) & 0xff;
                        sum[2] += px & 0xff;
                    }
                }
                let n = (d * d) as u32;
                let avg = |v: u32| (v + n / 2) / n;
                self.out[y * w + x] = (avg(sum[0]) << 16) | (avg(sum[1]) << 8) | avg(sum[2]);
            }
        }
        &self.out
    }

    pub fn clear(&mut self, color: Color) {
        self.pixels.fill(color.to_x11_pixel());
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        let s = self.scale;
        let p = color.to_x11_pixel();
        let x0 = (x * s).clamp(0, self.width as i32) as usize;
        let x1 = ((x + w) * s).clamp(0, self.width as i32) as usize;
        let y0 = (y * s).clamp(0, self.height as i32) as usize;
        let y1 = ((y + h) * s).clamp(0, self.height as i32) as usize;
        for row in y0..y1 {
            self.pixels[row * self.width + x0..row * self.width + x1].fill(p);
        }
    }

    pub fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        self.fill_rect(x, y, 1, 1, color);
    }

    pub fn hline(&mut self, x0: i32, x1: i32, y: i32, color: Color) {
        self.fill_rect(x0, y, x1 - x0, 1, color);
    }

    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, color: Color) {
        for (i, c) in text.chars().enumerate() {
            let glyph = get_glyph(c);
            let cx = x + i as i32 * CHAR_W;
            for (row, &bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if (bits >> (4 - col)) & 1 == 1 {
                        self.set_pixel(cx + col, y + row as i32, color);
                    }
                }
            }
        }
    }

    pub fn draw_text_right(&mut self, right: i32, y: i32, text: &str, color: Color) {
        self.draw_text(right - text_width(text), y, text, color);
    }

    /// Blend a device-pixel coverage mask at logical position (x, y).
    pub fn draw_alpha(&mut self, x: i32, y: i32, bm: &Bitmap, color: Color) {
        let (ox, oy) = (x * self.scale, y * self.scale);
        for by in 0..bm.h {
            let py = oy + by as i32;
            if py < 0 || py as usize >= self.height {
                continue;
            }
            for bx in 0..bm.w {
                let px = ox + bx as i32;
                let a = bm.alpha[by * bm.w + bx] as u32;
                if a == 0 || px < 0 || px as usize >= self.width {
                    continue;
                }
                let i = py as usize * self.width + px as usize;
                let bg = self.pixels[i];
                let mix = |fg: u8, shift: u32| ((fg as u32 * a + ((bg >> shift) & 0xff) * (255 - a)) / 255) << shift;
                self.pixels[i] = mix(color.r, 16) | mix(color.g, 8) | mix(color.b, 0);
            }
        }
    }

    /// 1px frame with clipped corners
    pub fn draw_frame(&mut self, color: Color) {
        let w = (self.width as i32) / self.scale;
        let h = (self.height as i32) / self.scale;
        self.hline(2, w - 2, 0, color);
        self.hline(2, w - 2, h - 1, color);
        self.fill_rect(0, 2, 1, h - 4, color);
        self.fill_rect(w - 1, 2, 1, h - 4, color);
        for (x, y) in [(1, 1), (w - 2, 1), (1, h - 2), (w - 2, h - 2)] {
            self.set_pixel(x, y, color);
        }
    }

    pub fn draw_box(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        self.hline(x, x + w, y, color);
        self.hline(x, x + w, y + h - 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    /// 7×7 "×" glyph
    pub fn draw_icon_close(&mut self, x: i32, y: i32, color: Color) {
        for i in 0..7 {
            self.set_pixel(x + i, y + i, color);
            self.set_pixel(x + 6 - i, y + i, color);
        }
    }

    /// 7×7 "_" glyph
    pub fn draw_icon_minimize(&mut self, x: i32, y: i32, color: Color) {
        self.fill_rect(x, y + 5, 7, 2, color);
    }

    /// 7×7 gear glyph
    pub fn draw_icon_gear(&mut self, x: i32, y: i32, color: Color) {
        const ROWS: [u8; 7] = [
            0b0010100, 0b0111110, 0b1110111, 0b0100010, 0b1110111, 0b0111110, 0b0010100,
        ];
        for (row, bits) in ROWS.iter().enumerate() {
            for col in 0..7 {
                if (bits >> (6 - col)) & 1 == 1 {
                    self.set_pixel(x + col, y + row as i32, color);
                }
            }
        }
    }

    /// Button with centered label; `active` fills it with the accent color.
    pub fn draw_button(&mut self, r: Rect, label: &str, active: bool, hovered: bool) {
        let (bg, fg, border) = if active {
            (ACCENT, Color::rgb(10, 14, 22), ACCENT)
        } else if hovered {
            (HOVER_BG, TEXT, TEXT_DIM)
        } else {
            (PANEL_BG, TEXT_MUTED, BORDER)
        };
        self.fill_rect(r.x, r.y, r.w, r.h, bg);
        self.draw_box(r.x, r.y, r.w, r.h, border);
        let tx = r.x + (r.w - text_width(label)) / 2;
        let ty = r.y + (r.h - CHAR_H) / 2;
        self.draw_text(tx, ty, label, fg);
    }
}

pub fn text_width(text: &str) -> i32 {
    let n = text.chars().count() as i32;
    if n == 0 {
        0
    } else {
        n * CHAR_W - 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}
