//! Reactive backdrop for the Music page: instead of a bar visualizer, the
//! whole page moves with the song. Soft glows breathe with the bass, mids and
//! highs, rings ripple out from the cover on each beat, and small outlined
//! shapes drift upward and spin with the treble. Colours come from the cover.
//!
//! Painted behind the page content and only while the Music page is shown,
//! from the same `loopback::visualizer_spectrum()` the bars used. It never
//! allocates layout, so a live signal can't move any control.

use super::{mix, t};
use eframe::egui::{self, epaint::Mesh, Color32, Pos2, Rect, Shape, Stroke};

/// Beat rings live this long (seconds).
const RING_LIFE: f32 = 1.6;
const MAX_RINGS: usize = 8;
/// Floating outline shapes across the page.
const SHAPES: usize = 18;

struct Ring {
    born: f64,
    strength: f32,
    color: usize,
}

pub struct Scene {
    /// Eased bass / mid / high, 0..1.
    energy: [f32; 3],
    /// Slow running bass average; a beat is bass jumping above it.
    bass_avg: f32,
    last_beat: f64,
    rings: Vec<Ring>,
    /// Drift clock: runs faster the louder the music.
    phase: f32,
    last_time: Option<f64>,
    palette_key: String,
    palette: [Color32; 3],
    /// The cover as last laid out this frame; halo and beat rings start there.
    pub art: Option<Rect>,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            energy: [0.0; 3],
            bass_avg: 0.0,
            last_beat: 0.0,
            rings: Vec::new(),
            phase: 0.0,
            last_time: None,
            palette_key: String::new(),
            palette: theme_palette(),
            art: None,
        }
    }
}

impl Scene {
    /// Feeds one frame of spectrum (32 bins, 0..1). `art` is the playing
    /// cover (key + pixels) for the palette. Returns true while anything is
    /// still moving, so the caller keeps repainting after the music stops.
    pub fn update(&mut self, now: f64, bins: &[f32; 32], art: Option<(&str, &image::RgbaImage)>) -> bool {
        let dt = self.last_time.map_or(0.0, |l| (now - l).clamp(0.0, 0.1)) as f32;
        self.last_time = Some(now);

        match art {
            Some((key, img)) if key != self.palette_key => {
                self.palette_key = key.to_string();
                self.palette = cover_palette(img).unwrap_or_else(theme_palette);
            }
            None if !self.palette_key.is_empty() => {
                self.palette_key.clear();
                self.palette = theme_palette();
            }
            _ => {}
        }

        let band = |r: std::ops::Range<usize>| {
            let n = r.len() as f32;
            (bins[r].iter().map(|v| v.clamp(0.0, 1.0)).sum::<f32>() / n).sqrt()
        };
        let raw = [band(0..4), band(4..16), band(16..32)];
        for (e, r) in self.energy.iter_mut().zip(raw) {
            // Fast attack, slower release: punchy but not flickery.
            let k = if r > *e { 18.0 } else { 4.0 };
            *e += (r - *e) * (1.0 - (-k * dt).exp());
        }
        self.bass_avg += (raw[0] - self.bass_avg) * (1.0 - (-1.5 * dt).exp());
        if raw[0] > 0.2 && raw[0] > self.bass_avg * 1.25 + 0.08 && now - self.last_beat > 0.22 {
            self.last_beat = now;
            if self.rings.len() >= MAX_RINGS {
                self.rings.remove(0);
            }
            let color = self.rings.last().map_or(0, |r| (r.color + 1) % 3);
            self.rings.push(Ring { born: now, strength: (raw[0] - self.bass_avg).clamp(0.1, 1.0), color });
        }
        self.rings.retain(|r| ((now - r.born) as f32) < RING_LIFE);

        let loud = (self.energy[0] + self.energy[1] + self.energy[2]) / 3.0;
        self.phase += dt * (0.12 + 0.9 * loud);
        !self.rings.is_empty() || self.energy.iter().any(|e| *e > 0.005)
    }

    /// Cover "breath" in points, for a paint-only pulse of the art.
    pub fn pulse(&self) -> f32 {
        self.energy[0] * 4.0
    }

    /// Card border tinted toward the cover colour on the bass.
    pub fn edge(&self, border: Color32) -> Color32 {
        mix(border, self.palette[0], (self.energy[0] * 0.9).min(0.8))
    }

    /// Inside the player card (above its backdrop, under its text): a
    /// cover-tinted halo that swells with the bass, plus the beat rings, which
    /// the card would otherwise hide.
    pub fn card_layer(&self, now: f64) -> Vec<Shape> {
        let Some(art) = self.art else { return Vec::new() };
        let a = if t().is_light() { 0.35 } else { 0.6 };
        let r = art.width().max(art.height()) * (0.9 + 0.4 * self.energy[0]);
        let mut out = vec![glow(art.center(), r, self.palette[0], a * (0.35 + 0.65 * self.energy[0]))];
        self.rings(now, art.center(), &mut out);
        out
    }

    fn rings(&self, now: f64, anchor: Pos2, out: &mut Vec<Shape>) {
        let light = t().is_light();
        for ring in &self.rings {
            let age = ((now - ring.born) as f32 / RING_LIFE).clamp(0.0, 1.0);
            let fade = (1.0 - age) * (1.0 - age);
            let r = 36.0 + age * 520.0 * (0.8 + ring.strength * 0.6);
            let col = self.palette[ring.color].gamma_multiply(if light { 0.5 } else { 0.7 } * fade);
            out.push(Shape::circle_stroke(anchor, r, Stroke::new(0.8 + 3.0 * fade * ring.strength, col)));
        }
    }

    /// The page backdrop filling `area`: glows, beat rings and drifting shapes.
    pub fn shapes(&self, now: f64, area: Rect) -> Vec<Shape> {
        let light = t().is_light();
        // Glows read as murk on light themes; keep them fainter there.
        let strength = if light { 0.45 } else { 1.0 };
        let [bass, mid, high] = self.energy;
        let mut out = Vec::with_capacity(4 + self.rings.len() + SHAPES);
        let ph = self.phase;
        let (w, h) = (area.width(), area.height());
        let base_r = w.max(h) * 0.3;

        // Glows: each orb follows its own slow Lissajous path, kept to the
        // upper part (the player) so the library text below stays crisp.
        let orbs: [(f32, f32, f32, usize, f32); 4] = [
            // (speed, x offset, y offset, colour, band drive)
            (0.50, 0.0, 1.3, 0, bass),
            (0.37, 2.1, 0.4, 1, mid),
            (0.29, 4.0, 2.6, 2, high),
            (0.43, 5.3, 4.4, 0, (bass + mid) * 0.5),
        ];
        for (speed, ox, oy, ci, drive) in orbs {
            let c = egui::pos2(
                area.center().x + (ph * speed + ox).sin() * w * 0.36,
                area.top() + h * 0.28 + (ph * speed * 0.8 + oy).cos() * h * 0.2,
            );
            let r = base_r * (0.85 + 0.45 * drive);
            let a = (0.13 + 0.42 * drive) * strength;
            out.push(glow(c, r, self.palette[ci], a));
        }

        // Beat rings rippling out from the cover (or the page centre).
        self.rings(now, self.art.map_or(area.center(), |a| a.center()), &mut out);

        // Small outlined shapes drifting up, spinning with the treble.
        for i in 0..SHAPES {
            let s = |k: u32| hash01(i as u32 * 7 + k);
            let sides = [3, 4, 6, 0][(s(1) * 4.0) as usize % 4];
            let rise = (s(2) + ph * (0.05 + 0.08 * s(3))).fract();
            let x = area.left() + (s(4) + 0.03 * (ph * 0.7 + s(5) * 6.0).sin()) * w;
            let y = area.bottom() + 30.0 - rise * (h + 60.0);
            let size = (6.0 + 16.0 * s(6)) * (1.0 + 0.7 * high);
            let rot = ph * (s(7) - 0.5) * 3.0 + high * 1.5 * (s(8) - 0.5);
            // Fade in from the bottom and out at the top.
            let edge = (rise * 6.0).min((1.0 - rise) * 6.0).min(1.0);
            let a = (0.08 + 0.32 * high.max(mid * 0.6)) * edge * strength;
            let col = self.palette[i % 3].gamma_multiply(a);
            let stroke = Stroke::new(1.4, col);
            let center = egui::pos2(x, y);
            if sides == 0 {
                out.push(Shape::circle_stroke(center, size * 0.6, stroke));
            } else {
                let pts = (0..sides)
                    .map(|k| {
                        let ang = rot + k as f32 * std::f32::consts::TAU / sides as f32;
                        center + egui::vec2(ang.cos(), ang.sin()) * size * 0.7
                    })
                    .collect();
                out.push(Shape::closed_line(pts, stroke));
            }
        }
        out
    }
}

/// Radial glow: bright centre fading to transparent, as one vertex-coloured
/// mesh (no texture, no blur pass).
fn glow(center: Pos2, radius: f32, color: Color32, alpha: f32) -> Shape {
    const SEG: u32 = 48;
    let mut mesh = Mesh::default();
    let inner = color.gamma_multiply(alpha);
    let mid = color.gamma_multiply(alpha * 0.45);
    mesh.colored_vertex(center, inner);
    for k in 0..SEG {
        let ang = k as f32 * std::f32::consts::TAU / SEG as f32;
        let dir = egui::vec2(ang.cos(), ang.sin());
        mesh.colored_vertex(center + dir * radius * 0.45, mid);
        mesh.colored_vertex(center + dir * radius, Color32::TRANSPARENT);
    }
    for k in 0..SEG {
        let (m0, o0) = (1 + 2 * k, 2 + 2 * k);
        let (m1, o1) = (1 + 2 * ((k + 1) % SEG), 2 + 2 * ((k + 1) % SEG));
        mesh.add_triangle(0, m0, m1);
        mesh.add_triangle(m0, o0, m1);
        mesh.add_triangle(m1, o0, o1);
    }
    Shape::mesh(mesh)
}

/// Stable pseudo-random 0..1 per index, so shapes keep their identity.
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0xffff) as f32 / 65535.0
}

fn theme_palette() -> [Color32; 3] {
    let th = t();
    [th.accent, th.accent_light, mix(th.accent, Color32::WHITE, 0.35)]
}

/// Three vivid, distinct colours from the cover; None for grey/flat art.
fn cover_palette(img: &image::RgbaImage) -> Option<[Color32; 3]> {
    let small = image::imageops::resize(img, 8, 8, image::imageops::FilterType::Triangle);
    // (saturation * brightness, hue, rgb) per pixel, most vivid first.
    let mut px: Vec<(f32, f32, [u8; 3])> = small
        .pixels()
        .map(|p| {
            let [r, g, b, _] = p.0;
            let (h, s, v) = hsv(r, g, b);
            (s * v, h, [r, g, b])
        })
        .collect();
    px.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut picked: Vec<(f32, [u8; 3])> = Vec::new();
    for (score, hue, rgb) in &px {
        // Dull colours (beige, grey) read as smudges, especially on light themes.
        if *score < 0.22 {
            break;
        }
        let far = picked.iter().all(|(h, _)| hue_dist(*h, *hue) > 0.08);
        if far {
            picked.push((*hue, *rgb));
            if picked.len() == 3 {
                break;
            }
        }
    }
    let first = *picked.first()?;
    while picked.len() < 3 {
        picked.push(first); // one-colour cover: reuse it
    }
    // Lift dark cover colours so glows still glow.
    let lift = |[r, g, b]: [u8; 3]| {
        let c = Color32::from_rgb(r, g, b);
        let (_, _, v) = hsv(r, g, b);
        if v < 0.6 {
            mix(c, Color32::WHITE, (0.6 - v) * 0.8)
        } else {
            c
        }
    };
    Some([lift(picked[0].1), lift(picked[1].1), lift(picked[2].1)])
}

fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let s = if max > 0.0 { d / max } else { 0.0 };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, max)
}

fn hue_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
    d.min(1.0 - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_spawns_ring_and_scene_settles() {
        let mut s = Scene::default();
        let quiet = [0.02; 32];
        let mut now = 0.0;
        for _ in 0..60 {
            now += 1.0 / 60.0;
            s.update(now, &quiet, None);
        }
        assert!(s.rings.is_empty());
        let mut hit = quiet;
        hit[..4].fill(0.9);
        now += 1.0 / 60.0;
        s.update(now, &hit, None);
        assert_eq!(s.rings.len(), 1);
        // Silence: rings expire and energy decays, so repaints stop.
        let mut moving = true;
        for _ in 0..600 {
            now += 1.0 / 60.0;
            moving = s.update(now, &[0.0; 32], None);
        }
        assert!(!moving);
    }

    #[test]
    fn palette_from_vivid_cover_and_none_for_grey() {
        let mut img = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 30, 40, 255]));
        for x in 8..16 {
            for y in 0..16 {
                img.put_pixel(x, y, image::Rgba([30, 60, 220, 255]));
            }
        }
        let p = cover_palette(&img).expect("vivid cover");
        assert!(p[0].r() > p[0].b() || p[0].b() > p[0].r());
        assert_ne!(p[0], p[1]);
        let grey = image::RgbaImage::from_pixel(16, 16, image::Rgba([120, 120, 120, 255]));
        assert!(cover_palette(&grey).is_none());
    }
}
