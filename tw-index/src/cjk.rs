// CJK text (stock names) rasterized from a system font. The bitmap font only covers ASCII.

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};
use std::collections::HashMap;
use std::fs;
use std::process::Command;

/// 8-bit coverage mask in device pixels
pub struct Bitmap {
    pub w: usize,
    pub h: usize,
    pub alpha: Vec<u8>,
}

const FALLBACK_FONTS: &[(&str, u32)] = &[
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 3), // index 3 = TC
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 3),
    ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", 3),
    ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0),
    ("/usr/share/fonts/truetype/arphic/uming.ttc", 0),
];

/// Ask fontconfig (if installed) for a Traditional Chinese face, else try well-known paths.
fn find_font() -> Option<(String, u32)> {
    let fc = Command::new("fc-match")
        .args(["-f", "%{file}|%{index}", "sans-serif:lang=zh-tw"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            let (file, idx) = s.trim().split_once('|')?;
            Some((file.to_string(), idx.parse().unwrap_or(0)))
        });
    fc.into_iter()
        .chain(FALLBACK_FONTS.iter().map(|&(p, i)| (p.to_string(), i)))
        .find(|(p, _)| fs::metadata(p).is_ok())
}

fn rasterize(font: &FontVec, text: &str, px: f32) -> Option<Bitmap> {
    let scaled = font.as_scaled(PxScale::from(px));
    let ascent = scaled.ascent();
    let h = (ascent - scaled.descent()).ceil() as usize;

    let mut outlines = Vec::new();
    let mut x = 0.0f32;
    let mut prev = None;
    for c in text.chars() {
        let id = scaled.glyph_id(c);
        if let Some(p) = prev {
            x += scaled.kern(p, id);
        }
        let glyph = id.with_scale_and_position(px, point(x, ascent));
        outlines.extend(font.outline_glyph(glyph));
        x += scaled.h_advance(id);
        prev = Some(id);
    }
    let w = x.ceil() as usize;
    if w == 0 || h == 0 {
        return None;
    }

    let mut alpha = vec![0u8; w * h];
    for o in &outlines {
        let b = o.px_bounds();
        o.draw(|gx, gy, cov| {
            let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                let a = &mut alpha[py as usize * w + px as usize];
                *a = (*a).max((cov.clamp(0.0, 1.0) * 255.0) as u8);
            }
        });
    }

    // Trim empty rows so the tooltip hugs the ink (CJK line metrics are tall)
    let ink = |r: usize| alpha[r * w..(r + 1) * w].iter().any(|&a| a > 0);
    let top = (0..h).find(|&r| ink(r))?;
    let bottom = (0..h).rev().find(|&r| ink(r))? + 1;
    Some(Bitmap {
        w,
        h: bottom - top,
        alpha: alpha[top * w..bottom * w].to_vec(),
    })
}

/// Rendered strings keyed by (text, pixel size). The font file is loaded only on a
/// cache miss and dropped afterwards, so the ~20 MB CJK font doesn't stay resident.
#[derive(Default)]
pub struct TextCache {
    font: Option<Option<(String, u32)>>,
    cache: HashMap<(String, u32), Option<Bitmap>>,
}

impl TextCache {
    pub fn get(&mut self, text: &str, px: u32) -> Option<&Bitmap> {
        let key = (text.to_string(), px);
        if !self.cache.contains_key(&key) {
            let source = self.font.get_or_insert_with(|| {
                let f = find_font();
                if f.is_none() {
                    eprintln!("[tw-index] No CJK font found; stock names disabled");
                }
                f
            });
            let bitmap = source.as_ref().and_then(|(path, index)| {
                let data = fs::read(path).ok()?;
                let font = FontVec::try_from_vec_and_index(data, *index).ok()?;
                rasterize(&font, text, px as f32)
            });
            self.cache.insert(key.clone(), bitmap);
        }
        self.cache.get(&key)?.as_ref()
    }
}
