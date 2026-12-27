//! 3D spectrum terrain view for OpenMultiband, showing frequency energy over the last 3 seconds
//! with red gain reduction, green upward lift, and active crossover frequency markers along the
//! front edge. Rendered into a cached image at 10 Hz so intermediate 30 Hz frames just copy it.

use std::collections::VecDeque;
use std::sync::Arc;

use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Cmd, Point, Rect, Scene};

use super::{analyser, kit, raster, MultibandEditor, DISPLAY, WIDTH, HEIGHT};
use crate::{MAX_SPLITS, P_XOVER_BASE};

pub const BANDS3: usize = 72;
pub const SPEC3_SIZE: usize = 8192;
const SUB: usize = 2;
pub const F3_LO: f32 = 20.0;
pub const F3_HI: f32 = 20_000.0;
pub const ROW_HZ: f32 = 6.0;
pub const ROWS3: usize = 18;
const SECONDS3: usize = 3;
const DB3_LO: f32 = -90.0;
const DB3_HI: f32 = -12.0;
const FRONT_GAP: f32 = 22.0;
const BACK_AT: f32 = 0.22;
const FRONT_H: f32 = 0.44;
const BACK_SCALE: f32 = 0.52;
const F_LABELS: [(f32, &str); 9] = [
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1000.0, "1k"),
    (2000.0, "2k"),
    (5000.0, "5k"),
    (10_000.0, "10k"),
    (20_000.0, "20k"),
];

#[derive(Clone, Copy)]
pub struct Well {
    pub bg: C,
    pub grid: C,
    pub text: C,
    pub ridge: C,
    heat: [(f32, u32); 5],
}

const DARK_WELL: Well = Well {
    bg: C(0xff0a_0e14),
    grid: C(0xff26_2e38),
    text: C(0xff8a_949b),
    ridge: C(0xffff_ffff),
    heat: [(0.0, 0x14_286e), (0.35, 0x1f_6fd0), (0.65, 0x2e_c8e0), (0.85, 0xb4_f0f5), (1.0, 0xfa_faf0)],
};

const LIGHT_WELL: Well = Well {
    bg: C(0xfff4_f6f9),
    grid: C(0xffcf_d6df),
    text: C(0xff5a_6470),
    ridge: C(0xff10_1820),
    heat: [(0.0, 0xd6_e4f2), (0.35, 0x8c_b8e6), (0.65, 0x2f_7fd6), (0.85, 0x1c_4fa8), (1.0, 0x0c_2460)],
};

pub fn well(t: &super::theme::Theme) -> Well {
    let c = t.plot_bg.0;
    let luma = 0.2126 * ((c >> 16) & 255) as f32 + 0.7152 * ((c >> 8) & 255) as f32 + 0.0722 * (c & 255) as f32;
    if luma > 128.0 { Well { bg: t.plot_bg, ..LIGHT_WELL } } else { DARK_WELL }
}

const GR_COLOUR: C = C(0xffe8_3a3a);
const LIFT_COLOUR: C = C(0xff2f_b36a);
const HEAT_STEPS: f32 = 12.0;

impl Well {
    fn heat(&self, v: f32) -> C {
        let v = v.clamp(0.0, 1.0);
        let i = self.heat.iter().position(|(at, _)| *at >= v).unwrap_or(self.heat.len() - 1).max(1);
        let ((a, ca), (b, cb)) = (self.heat[i - 1], self.heat[i]);
        let f = if b > a { (v - a) / (b - a) } else { 1.0 };
        C(0xff00_0000 | raster::blend(ca, C(cb), f))
    }
}

pub type Row3 = ([f32; BANDS3], [f32; BANDS3]);

pub struct Terrain {
    pub spec: [analyser::Spectrum; 2],
    pub rows: VecDeque<Row3>,
    pub written: u64,
    acc: f32,
}

impl Default for Terrain {
    fn default() -> Self {
        Self {
            spec: std::array::from_fn(|_| analyser::Spectrum::new(SPEC3_SIZE, BANDS3, F3_LO, F3_HI).instant()),
            rows: VecDeque::from(vec![([0.0; BANDS3], [0.0; BANDS3]); ROWS3]),
            written: 0,
            acc: 0.0,
        }
    }
}

fn norm(db: f32) -> f32 {
    ((db - DB3_LO) / (DB3_HI - DB3_LO)).clamp(0.0, 1.0)
}

fn mix(a: C, b: C, t: f32) -> C {
    C(0xff00_0000 | raster::blend(a.0 & 0x00ff_ffff, b, t))
}

fn row_geom(t: f32) -> (f32, f32, f32, f32) {
    let depth = 1.0 - (1.0 - t) * (1.0 - t);
    let scale = 1.0 - (1.0 - BACK_SCALE) * depth;
    let front = DISPLAY.1 + DISPLAY.3 - FRONT_GAP;
    let back = DISPLAY.1 + DISPLAY.3 * BACK_AT;
    let w = DISPLAY.2 * scale;
    (DISPLAY.0 + (DISPLAY.2 - w) * 0.5, w, front + (back - front) * depth, DISPLAY.3 * FRONT_H * scale)
}

fn x_of(f: f32) -> f32 {
    DISPLAY.0 + DISPLAY.2 * (f / F3_LO).ln() / (F3_HI / F3_LO).ln()
}

fn spline(v: &[f32; BANDS3]) -> Vec<f32> {
    let at = |k: isize| v[k.clamp(0, BANDS3 as isize - 1) as usize];
    let mut out = Vec::with_capacity((BANDS3 - 1) * SUB + 1);
    for k in 0..BANDS3 as isize - 1 {
        let (p0, p1, p2, p3) = (at(k - 1), at(k), at(k + 1), at(k + 2));
        for j in 0..SUB {
            let t = j as f32 / SUB as f32;
            let (t2, t3) = (t * t, t * t * t);
            let y = 0.5 * (2.0 * p1 + (p2 - p0) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t3);
            out.push(y.clamp(0.0, 1.0));
        }
    }
    out.push(v[BANDS3 - 1]);
    out
}

impl Terrain {
    pub fn feed(&mut self, taps: &[Vec<f32>; 4], sr: f32, dt: f32) -> bool {
        self.acc += dt.max(0.0);
        if self.acc < 1.0 / ROW_HZ {
            return false;
        }
        self.acc = (self.acc - 1.0 / ROW_HZ).min(1.0 / ROW_HZ);
        let [a, b, c, d] = taps;
        self.spec[0].update(a, Some(b), sr, dt);
        self.spec[1].update(c, Some(d), sr, dt);
        let smooth = |db: &[f32]| -> [f32; BANDS3] {
            std::array::from_fn(|k| {
                let at = |d: isize| db[(k as isize + d).clamp(0, BANDS3 as isize - 1) as usize];
                norm((at(-2) + 4.0 * at(-1) + 6.0 * at(0) + 4.0 * at(1) + at(2)) / 16.0)
            })
        };
        let row = (smooth(&self.spec[0].db), smooth(&self.spec[1].db));
        let unchanged = self.rows.iter().all(|r| {
            r.0.iter().zip(row.0.iter()).all(|(a, b)| a.to_bits() == b.to_bits())
                && r.1.iter().zip(row.1.iter()).all(|(a, b)| a.to_bits() == b.to_bits())
        });
        if !unchanged {
            self.rows.pop_front();
            self.rows.push_back(row);
            self.written += 1;
        }
        true
    }
}

pub struct TerrainImage {
    made_for: Option<(u64, u32, u64)>,
    static_for: Option<(u32, u64)>,
    static_px: Vec<u32>,
    /// A row came since the last picture, also one that was skipped as unchanged.
    pub row_due: bool,
    scene: Option<Scene>,
    fast: TerrainFast,
    px: Option<Arc<[u32]>>,
    layer_img: Option<Arc<openplugin::dri::goodlookindri::scene::Image>>,
    fb: Option<goodlookindri_shell::raster::Framebuffer>,
    /// None while the picture sits in the canvas's cached static layer; Some while it must be
    /// drawn over that layer in the live scene (the canvas layer was built for an older picture).
    pub img: Option<Arc<openplugin::dri::goodlookindri::scene::Image>>,
}

impl Default for TerrainImage {
    fn default() -> Self {
        Self { made_for: None, static_for: None, static_px: Vec::new(), row_due: false, scene: None, fast: TerrainFast::default(), px: None, layer_img: None, fb: None, img: None }
    }
}

/// Exact replay of the terrain's opaque solid rectangles and strokes, straight into the
/// framebuffer: the same IEEE operations in the same order as goodlookindri-shell's raster.rs,
/// visiting only pixels whose coverage can be above zero. Everything else goes to the SDK.
/// Exact only for ordinary coordinates: a finite point near 1e9 differs in the column range.
#[derive(Default)]
struct TerrainFast {
    xs: Vec<f32>,
    d: Vec<f32>,
    cov: Vec<f32>,
    sp: Vec<Point>,
    slow: Scene,
}

#[inline(always)]
fn blend_px(dst: &mut u32, r: f32, g: f32, b: f32, a: f32) {
    let d = *dst;
    let mix = |s: f32, d: u32| (d as f32 + (s - d as f32) * a).round() as u32;
    *dst = (mix(r, (d >> 16) & 255) << 16) | (mix(g, (d >> 8) & 255) << 8) | mix(b, d & 255);
}

impl TerrainFast {
    fn replay(&mut self, fb: &mut goodlookindri_shell::raster::Framebuffer, scene: &Scene, s: f32) {
        if self.xs.len() != fb.width {
            self.xs = (0..fb.width).map(|x| x as f32 + 0.5).collect();
            self.d = vec![f32::MAX; fb.width];
            self.cov = vec![0.0; fb.width];
        }
        for cmd in &scene.cmds {
            match cmd {
                Cmd::FillRect { rect, top, bottom, .. }
                    if top == bottom && (top.0 >> 24) == 0xff && [rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.is_finite()) =>
                {
                    self.flush(fb, s);
                    self.fill_rect(fb, *rect, *top, s);
                }
                Cmd::StrokePoly { pts, color, width, closed: false }
                    if (color.0 >> 24) == 0xff && pts.len() >= 2 && pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) =>
                {
                    self.flush(fb, s);
                    self.stroke(fb, pts, *color, *width, s);
                }
                _ => self.slow.cmds.push(cmd.clone()),
            }
        }
        self.flush(fb, s);
    }

    fn flush(&mut self, fb: &mut goodlookindri_shell::raster::Framebuffer, s: f32) {
        if !self.slow.cmds.is_empty() {
            fb.replay(&self.slow, s);
            self.slow.cmds.clear();
        }
    }

    fn fill_rect(&mut self, fb: &mut goodlookindri_shell::raster::Framebuffer, r: Rect, color: C, s: f32) {
        let (x, y, w, h) = (r.x * s, r.y * s, r.w * s, r.h * s);
        let (cx, cy, hx, hy) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
        let (mut x0, mut x1) = (((x.floor() as i64) - 1).max(0) as usize, ((((x + w).ceil() as i64) + 1).max(0) as usize).min(fb.width));
        let (y0, y1) = (((y.floor() as i64) - 1).max(0) as usize, ((((y + h).ceil() as i64) + 1).max(0) as usize).min(fb.height));
        while x0 < x1 && (self.xs[x0] - cx).abs() - hx >= 0.5 {
            x0 += 1;
        }
        while x1 > x0 && (self.xs[x1 - 1] - cx).abs() - hx >= 0.5 {
            x1 -= 1;
        }
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (cr, cg, cb) = (((color.0 >> 16) & 255) as f32, ((color.0 >> 8) & 255) as f32, (color.0 & 255) as f32);
        let rgb = color.0 & 0x00ff_ffff;
        let mut deep: Option<bool> = None;
        for yy in y0..y1 {
            let py = yy as f32 + 0.5;
            let qy = (py - cy).abs() - hy;
            if qy >= 0.5 {
                continue;
            }
            let row = yy * fb.width;
            let dst = &mut fb.pixels[row + x0..row + x1];
            if qy <= -0.5 {
                if deep.is_none() {
                    let mut full = true;
                    for (k, &px) in self.xs[x0..x1].iter().enumerate() {
                        let qx = (px - cx).abs() - hx;
                        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
                        let d = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0);
                        let cov = (0.5 - d).clamp(0.0, 1.0);
                        self.cov[x0 + k] = cov;
                        full &= cov == 1.0;
                    }
                    deep = Some(full);
                }
                if deep == Some(true) {
                    dst.fill(rgb);
                } else {
                    for (p, &cov) in dst.iter_mut().zip(&self.cov[x0..x1]) {
                        if cov > 0.0 {
                            blend_px(p, cr, cg, cb, cov);
                        }
                    }
                }
            } else {
                for (p, &px) in dst.iter_mut().zip(&self.xs[x0..x1]) {
                    let qx = (px - cx).abs() - hx;
                    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
                    let d = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        blend_px(p, cr, cg, cb, cov);
                    }
                }
            }
        }
    }

    fn stroke(&mut self, fb: &mut goodlookindri_shell::raster::Framebuffer, pts: &[Point], color: C, width: f32, s: f32) {
        let hw = (width * s).max(1.0) * 0.5;
        self.sp.clear();
        self.sp.extend(pts.iter().map(|p| p.mul(s)));
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in &self.sp {
            bb = [bb[0].min(p.x), bb[1].min(p.y), bb[2].max(p.x), bb[3].max(p.y)];
        }
        let x0 = ((((bb[0] - hw).floor() as i64) - 1).max(0) as usize).min(fb.width);
        let x1 = (((((bb[2] + hw).ceil() as i64) + 1).max(0)) as usize).min(fb.width);
        let y0 = ((((bb[1] - hw).floor() as i64) - 1).max(0) as usize).min(fb.height);
        let y1 = (((((bb[3] + hw).ceil() as i64) + 1).max(0)) as usize).min(fb.height);
        let (cr, cg, cb) = (((color.0 >> 16) & 255) as f32, ((color.0 >> 8) & 255) as f32, (color.0 & 255) as f32);
        let reach = hw + 0.5 + 0.02;
        for yy in y0..y1 {
            let py = yy as f32 + 0.5;
            let (mut lo, mut hi) = (usize::MAX, 0usize);
            for k in 0..self.sp.len() - 1 {
                let (a, b) = (self.sp[k], self.sp[k + 1]);
                let (vx, vy) = (b.x - a.x, b.y - a.y);
                if a.y.min(b.y) - reach > py || a.y.max(b.y) + reach < py {
                    continue;
                }
                let (mut t0, mut t1) = (0.0f32, 1.0f32);
                if vy.abs() > 1e-3 {
                    let (u, v) = ((py - reach - a.y) / vy, (py + reach - a.y) / vy);
                    (t0, t1) = (u.min(v).max(0.0), u.max(v).min(1.0));
                    if t0 > t1 {
                        continue;
                    }
                }
                let (u, v) = (a.x + vx * t0, a.x + vx * t1);
                let xa = (((u.min(v) - reach - 0.6).floor() as i64).max(x0 as i64) as usize).min(x1);
                let xb = ((((u.max(v) + reach + 0.6).ceil() as i64) + 1).max(0).min(x1 as i64)) as usize;
                if xa >= xb {
                    continue;
                }
                (lo, hi) = (lo.min(xa), hi.max(xb));
                let l2 = vx * vx + vy * vy;
                let wy = py - a.y;
                // Squared distances: sqrt is monotone and correctly rounded, so sqrt(min s) is
                // bit-identical to min(sqrt s) and saves one sqrt per segment per pixel.
                if l2 > 0.0 {
                    let wyvy = wy * vy;
                    for (d, &px) in self.d[xa..xb].iter_mut().zip(&self.xs[xa..xb]) {
                        let wx = px - a.x;
                        let t = ((wx * vx + wyvy) / l2).clamp(0.0, 1.0);
                        let (dx, dy) = (wx - vx * t, wy - vy * t);
                        let e = dx * dx + dy * dy;
                        *d = if e < *d { e } else { *d };
                    }
                } else {
                    for (d, &px) in self.d[xa..xb].iter_mut().zip(&self.xs[xa..xb]) {
                        let wx = px - a.x;
                        let e = wx * wx + wy * wy;
                        *d = if e < *d { e } else { *d };
                    }
                }
            }
            if lo >= hi {
                continue;
            }
            let row = yy * fb.width;
            for (p, d) in fb.pixels[row + lo..row + hi].iter_mut().zip(&mut self.d[lo..hi]) {
                let cov = (0.5 - ((*d).sqrt() - hw)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_px(p, cr, cg, cb, cov);
                }
                *d = f32::MAX;
            }
        }
    }
}

impl MultibandEditor {
    pub(super) fn update_terrain_image(&mut self, scale: f32) {
        let mut xhash = (self.theme as u64) | ((self.panel.map_or(0, |p| p + 1) as u64) << 8) | ((self.active_bands() as u64) << 16);
        let splits = self.active_bands().saturating_sub(1).min(MAX_SPLITS);
        let mut xs = [0.0f32; MAX_SPLITS];
        for (k, x) in xs.iter_mut().take(splits).enumerate() {
            *x = self.values[P_XOVER_BASE + k];
        }
        xs[..splits].sort_by(|a, b| a.total_cmp(b));
        for f in &xs[..splits] {
            xhash = xhash.wrapping_mul(31).wrapping_add(f.to_bits() as u64);
        }
        let want = (self.terrain.written, scale.to_bits(), xhash);
        // The device scale is one global for all windows: every row sets it, or the curve fills keep another window's grid.
        if std::mem::take(&mut self.terrain_img.row_due) {
            openplugin::dri::goodlookindri::hardware::set_device_scale(scale);
        }
        if self.terrain_img.made_for == Some(want) && self.terrain_img.layer_img.is_some() {
            return;
        }
        let drawn = |bits: u32| {
            let v = f32::from_bits(bits);
            if v.is_finite() { v.clamp(0.25, 4.0) } else { 2.0 }
        };
        let same_static = self.terrain_img.made_for.is_some_and(|m| drawn(m.1) == drawn(want.1) && m.2 == want.2);
        self.damage.add_all();
        let (w, h) = ((WIDTH as f32 * scale).round() as usize, (HEIGHT as f32 * scale).round() as usize);
        let (x0, y0) = ((DISPLAY.0 * scale).round() as usize, (DISPLAY.1 * scale).round() as usize);
        let (dw, dh) = ((DISPLAY.2 * scale).round() as usize, (DISPLAY.3 * scale).round() as usize);
        let mut fb = match self.terrain_img.fb.take() {
            Some(fb) if fb.width == w && fb.height == h => fb,
            _ => goodlookindri_shell::raster::Framebuffer::new(w, h),
        };
        openplugin::dri::goodlookindri::hardware::set_device_scale(scale);
        let static_key = (scale.to_bits(), xhash);
        if self.terrain_img.static_for != Some(static_key) || self.terrain_img.static_px.len() != dw * dh {
            // Clear only the display slice of the offscreen buffer (4x fewer pixels than clearing the whole window).
            let bg = self.t().panel.0 & 0x00ff_ffff;
            for row in fb.pixels[y0 * w..].chunks_mut(w).take(dh) {
                row[x0..x0 + dw].fill(bg);
            }
            let mut sc = Scene::new();
            self.paint_3d_static(&mut sc);
            fb.replay(&sc, scale);
            let px = &mut self.terrain_img.static_px;
            px.clear();
            px.reserve(dw * dh);
            for row in fb.pixels[y0 * w..].chunks(w).take(dh) {
                px.extend_from_slice(&row[x0..x0 + dw]);
            }
            self.terrain_img.static_for = Some(static_key);
        } else {
            for (j, row) in fb.pixels[y0 * w..].chunks_mut(w).take(dh).enumerate() {
                row[x0..x0 + dw].copy_from_slice(&self.terrain_img.static_px[j * dw..(j + 1) * dw]);
            }
        }
        let mut sc = self.terrain_img.scene.take().unwrap_or_default();
        sc.clear();
        self.paint_3d_terrain(&mut sc);
        self.terrain_img.fast.replay(&mut fb, &sc, scale);
        self.terrain_img.scene = Some(sc);
        self.terrain_img.img = None;
        self.terrain_img.layer_img = None;
        if self.terrain_img.px.as_ref().is_none_or(|p| p.len() != dw * dh || Arc::strong_count(p) != 1) {
            self.terrain_img.px = Some(vec![0u32; dw * dh].into());
        }
        let px = Arc::get_mut(self.terrain_img.px.as_mut().unwrap()).unwrap();
        let mut k = 0;
        for row in fb.pixels[y0 * w..].chunks(w).take(dh) {
            for &p in &row[x0..x0 + dw] {
                px[k] = p | 0xff00_0000;
                k += 1;
            }
        }
        let buf = self.terrain_img.px.as_ref().unwrap().clone();
        let img = Arc::new(openplugin::dri::goodlookindri::scene::Image::new(dw as u32, dh as u32, buf));
        // A scale or theme/panel/crossover change also changes the canvas layer key, so the new
        // picture can go into that layer; a row change alone does not, so it is drawn live over it.
        // Only an opaque whole-pixel blit may go in the layer: a live picture over an old layer
        // picture must cover every pixel it replaces.
        let whole = |v: f32| (v - v.round()).abs() < 1e-3;
        let opaque = scale.is_finite()
            && (0.25..=4.0).contains(&scale)
            && [DISPLAY.0, DISPLAY.1, DISPLAY.2, DISPLAY.3].iter().all(|v| whole(*v * scale));
        self.terrain_img.img = if !same_static && opaque { None } else { Some(img.clone()) };
        self.terrain_img.layer_img = Some(img);
        self.terrain_img.fb = Some(fb);
        self.terrain_img.made_for = Some(want);
    }

    pub(super) fn paint_3d_terrain_cached(&self, s: &mut Scene) {
        match &self.terrain_img.img {
            Some(img) => {
                s.image(img, Rect::new(DISPLAY.0, DISPLAY.1, DISPLAY.2, DISPLAY.3), 1.0);
            }
            None => {
                if self.terrain_img.layer_img.is_none() {
                    self.paint_3d_terrain(s);
                }
            }
        }
    }

    pub(super) fn paint_3d_layer(&self, s: &mut Scene) {
        if let Some(img) = &self.terrain_img.layer_img {
            s.image(img, Rect::new(DISPLAY.0, DISPLAY.1, DISPLAY.2, DISPLAY.3), 1.0);
            return;
        }
        self.paint_3d_static(s);
    }

    fn paint_3d_static(&self, s: &mut Scene) {
        let t = self.t();
        let wl = well(t);
        kit::plot(s, t, DISPLAY);
        s.fill_round(Rect::new(DISPLAY.0, DISPLAY.1, DISPLAY.2, DISPLAY.3), 4.0, wl.bg, wl.bg, true);
        let (fl, fw, fb, _) = row_geom(0.0);
        let (bl, bw, bb, _) = row_geom(1.0);
        let ground = wl.grid.with_alpha(0.6);
        s.fill_poly(vec![Point::new(fl, fb), Point::new(fl + fw, fb), Point::new(bl + bw, bb), Point::new(bl, bb)], ground, ground);
        for sec in 1..SECONDS3 {
            let (l, w, b, _) = row_geom(sec as f32 / SECONDS3 as f32);
            s.line(Point::new(l, b), Point::new(l + w, b), wl.grid, 1.0);
        }
        s.line(Point::new(fl, fb), Point::new(fl + fw, fb), wl.grid, 1.0);
        // Active crossover perspective lines across the ground plane.
        for f in self.sorted_xovers() {
            let u = ((f / F3_LO).ln() / (F3_HI / F3_LO).ln()).clamp(0.0, 1.0);
            let xf = fl + fw * u;
            let xb = bl + bw * u;
            s.line(Point::new(xf, fb), Point::new(xb, bb), t.accent.with_alpha(0.55), 1.0);
        }
        for (f, label) in F_LABELS {
            let x = x_of(f).min(DISPLAY.0 + DISPLAY.2 - 12.0);
            s.line(Point::new(x, fb), Point::new(x, fb + 4.0), wl.grid, 1.0);
            s.text(Point::new(x, fb + 12.0), label, wl.text, 8.0, true);
        }
        kit::text_right(s, DISPLAY.0 + DISPLAY.2 - 6.0, DISPLAY.1 + 11.0, "Hz  ·  NOW AT THE FRONT", wl.text, 8.0);
        s.text(Point::new(DISPLAY.0 + 8.0, DISPLAY.1 + 11.0), "3D SPECTRUM  COLOUR = ENERGY", wl.text, 8.0, false);
        if self.panel.is_some() {
            return;
        }
        let (kx, ky) = (DISPLAY.0 + 8.0, DISPLAY.1 + 24.0);
        for i in 0..40 {
            let c = wl.heat(i as f32 / 39.0);
            s.fill_rect(Rect::new(kx + i as f32 * 2.0, ky, 2.0, 6.0), c, c, true);
        }
        s.text(Point::new(kx + 86.0, ky + 3.0), "QUIET TO LOUD", wl.text, 8.0, false);
        s.fill_rect(Rect::new(kx, ky + 12.0, 12.0, 6.0), GR_COLOUR, GR_COLOUR, true);
        s.text(Point::new(kx + 18.0, ky + 15.0), "CUT", wl.text, 8.0, false);
        s.fill_rect(Rect::new(kx + 56.0, ky + 12.0, 12.0, 6.0), LIFT_COLOUR, LIFT_COLOUR, true);
        s.text(Point::new(kx + 74.0, ky + 15.0), "LIFT", wl.text, 8.0, false);
    }

    pub(super) fn paint_3d_terrain(&self, s: &mut Scene) {
        let t = self.t();
        let wl = well(t);
        let tr = &self.terrain;
        let n = tr.rows.len();
        let points = (BANDS3 - 1) * SUB + 1;
        let x_at = |l: f32, w: f32, i: usize| l + w * i as f32 / (points - 1) as f32;
        type Ridge = (f32, f32, f32, f32, Vec<f32>, Vec<f32>);
        let ridges: Vec<Ridge> = (0..n)
            .map(|age| {
                let row = &tr.rows[n - 1 - age];
                let (l, w, base, h) = row_geom(age as f32 / (n - 1) as f32);
                (l, w, base, h, spline(&row.0), spline(&row.1))
            })
            .collect();
        let top_of = |age: usize| -> Vec<Point> {
            let (l, w, base, h, vi, vo) = &ridges[age];
            (0..points).map(|i| Point::new(x_at(*l, *w, i), base - h * vi[i].max(vo[i]))).collect()
        };
        for age in (0..n).rev() {
            let (l, w, base, h, vi, vo) = &ridges[age];
            let (l, w, base, h) = (*l, *w, *base, *h);
            let depth = age as f32 / (n - 1) as f32;
            let shade = 1.0 - 0.6 * depth;
            let y = |v: f32| base - h * v;
            let top = top_of(age);
            let inp: Vec<Point> = (0..points).map(|i| Point::new(x_at(l, w, i), y(vi[i]))).collect();
            let out: Vec<Point> = (0..points).map(|i| Point::new(x_at(l, w, i), y(vo[i]))).collect();
            let floor: Vec<f32> = if age == 0 {
                vec![base; points]
            } else {
                let front = top_of(age - 1);
                let mut j = 0;
                top.iter()
                    .map(|p| {
                        while j + 2 < front.len() && front[j + 1].x < p.x {
                            j += 1;
                        }
                        let (a, b) = (front[j], front[j + 1]);
                        let f = if b.x > a.x { ((p.x - a.x) / (b.x - a.x)).clamp(0.0, 1.0) } else { 0.0 };
                        (a.y + (b.y - a.y) * f).min(base)
                    })
                    .collect()
            };
            let lower_of = |pts: &[Point], other: &[Point]| -> Vec<Point> {
                pts.iter().zip(other).zip(&floor).map(|((p, q), fl)| Point::new(p.x, q.y.min(*fl).max(p.y))).collect()
            };
            let body_floor: Vec<Point> = top.iter().zip(&floor).map(|(p, fl)| Point::new(p.x, fl.max(p.y))).collect();
            let step = |i: usize| (vo[i] * HEAT_STEPS).round();
            let mut a = 0;
            while a < points - 1 {
                let q = step(a);
                let mut b = a + 1;
                while b < points - 1 && step(b) == q {
                    b += 1;
                }
                kit::between(s, &top[a..=b], &body_floor[a..=b], mix(wl.bg, wl.heat(q / HEAT_STEPS), 0.45 + 0.55 * shade));
                a = b;
            }
            let cut_lower = lower_of(&inp, &out);
            if inp.iter().zip(&cut_lower).any(|(p, q)| q.y - p.y > 0.5) {
                kit::between(s, &inp, &cut_lower, GR_COLOUR);
            }
            let add_lower = lower_of(&out, &inp);
            if out.iter().zip(&add_lower).any(|(p, q)| q.y - p.y > 0.5) {
                kit::between(s, &out, &add_lower, LIFT_COLOUR);
            }
            let ridge = if age == 0 { wl.ridge } else { mix(wl.bg, wl.ridge, 0.08 + 0.2 * shade) };
            kit::curve(s, top, ridge, if age == 0 { 1.4 } else { 0.8 });
        }
        for sec in 1..SECONDS3 {
            let (_, _, b, _) = row_geom(sec as f32 / SECONDS3 as f32);
            let tag = format!("-{sec} s");
            let w = goodlookindri_shell::text::width(&tag, 8.0);
            let right = DISPLAY.0 + DISPLAY.2 - 6.0;
            s.fill_round(Rect::new(right - w - 5.0, b - 6.5, w + 10.0, 13.0), 3.0, wl.bg, wl.bg, true);
            kit::text_right(s, right, b, &tag, wl.text, 8.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::MultibandEditor;
    use openplugin::core::{Editor, EditorHost};

    #[test]
    fn clamped_scale_changes_keep_the_3d_picture() {
        for (from, to) in [(5.0f32, 4.0f32), (8.0, 4.0), (4.0, 5.0), (0.2, 0.25), (0.25, 0.2)] {
            let mut e = MultibandEditor::new(EditorHost::detached());
            e.set_view3d(true);
            let _ = e.render(from);
            let got = e.render(to);
            let mut fresh = MultibandEditor::new(EditorHost::detached());
            fresh.set_view3d(true);
            let want = fresh.render(to);
            assert_eq!((got.width, got.height), (want.width, want.height), "{from}->{to}");
            let diff = got.pixels.iter().zip(want.pixels).filter(|(a, b)| a != b).count();
            assert_eq!(diff, 0, "{from}->{to}: {diff} pixels differ");
        }
    }
}
