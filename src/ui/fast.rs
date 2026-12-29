//! The editor's frame, painted as `SceneCanvas::frame_damaged` paints it: the static layer is kept, and
//! a damaged frame restores the layer inside each damage rectangle and replays the live scene clipped
//! to it. Curves and solid rectangles, most of a live frame, are rasterised here with the SDK's
//! arithmetic; every other command goes to `Framebuffer::replay`, in order.

use goodlookindri_shell::raster::Framebuffer;
use openplugin::core::editor::DamageRect;
use openplugin::core::Frame;
use openplugin::dri::goodlookindri::color::Color;
use openplugin::dri::goodlookindri::scene::{Cmd, FontId, Point, Rect, Scene, Shape};
use openplugin::dri::goodlookindri::{draw, hardware};
use std::sync::Mutex;

/// The SDK's limits on damage: rectangles drawn one by one, and the share of the frame above which a
/// full repaint is cheaper.
const MAX_PIXEL_RECTS: usize = 6;
const FULL_SHARE: f64 = 0.6;
/// The share of the layer above which a whole paint can be cheaper than a patch: on SDK 5fd88a8 real editor patches
/// took 0.01 to 0.92 of a whole paint at scales 1 and 2; with five or more large knobs moving at once up to 2.5, as
/// long as before. Six or more rectangles over 0.3 of the layer took 1.78 to 3.55 of a whole paint, so the layer keeps
/// `MAX_PIXEL_RECTS`.
const LAYER_SHARE: f64 = 0.3;
/// Layer rectangles closer than this, in device pixels, are joined before painting.
const LAYER_GAP: usize = 8;
/// The clip around a damage rectangle reaches this far past it, in device pixels.
const CLIP_SLACK: f32 = 0.01;
/// The most pixels a frame may have.
const MAX_PIXELS: f32 = 64.0 * 1024.0 * 1024.0;
/// The colour a layer starts from: the background `SceneCanvas` clears to, packed as its `clear` packs it.
const LAYER_CLEAR: u32 = 0x0010_1214;
/// How far a command's device box reaches past its geometry for anti-aliasing and rounding, in pixels.
const BOX_SLACK: f32 = 2.0;

/// The SDK's paint lock is private: this one serialises the frames that set the global scale.
static PAINT: Mutex<()> = Mutex::new(());

/// A damage rectangle in device pixels: x0, y0, x1, y1.
type PixelRect = (usize, usize, usize, usize);

/// The scale a frame is drawn at, and its size in pixels (`SceneCanvas::begin`).
pub fn frame_size(scale: f32) -> (f32, usize, usize) {
    let (width, height) = (super::WIDTH as f32, super::HEIGHT as f32);
    let scale = if scale.is_finite() {
        scale.clamp(0.25, 4.0)
    } else {
        2.0
    };
    let scale = scale.min((MAX_PIXELS / (width * height).max(1.0)).sqrt());
    (
        scale,
        (width * scale).round().max(1.0) as usize,
        (height * scale).round().max(1.0) as usize,
    )
}

/// The frame the editor shows, and what it keeps from the frame before.
pub struct Fast {
    /// The frame, as the last one left it: a damaged frame changes only the damage.
    fb: Framebuffer,
    /// The static layer, as `SceneCanvas` painted it.
    still: Vec<u32>,
    /// The key, width, height and scale bits the layer was painted for.
    layer_for: Option<(u64, usize, usize, u32)>,
    /// The last frame completed; a damaged frame builds on it.
    layered: bool,
    /// The 1 px ring around a damage rectangle, as it was before that rectangle's replay.
    ring: Vec<(usize, u32)>,
    /// The centre of each device column, `x + 0.5`.
    xs: Vec<f32>,
    /// Per column of the rectangle being filled, the x offset from its centre, less its half width.
    qx: Vec<f32>,
    /// Per column of the row being stroked, the least squared distance to a segment so far.
    dd: Vec<f32>,
    /// The font in effect at the next command; each replay starts at the default.
    font: FontId,
    /// Commands for `Framebuffer::replay`, in order, since the last hand-off.
    batch: Scene,
    /// Scratch for a curve's scaled points.
    pts: Vec<Point>,
    /// The scene the layer in `still` was painted from, where each of its parts starts in it, and the shape the
    /// layer was painted for: (structure key, w, h, scale bits). `layer_patch` compares against them.
    layer_scene: Scene,
    layer_marks: Vec<usize>,
    layer_shape: Option<(u64, usize, usize, u32)>,
    /// Set by a layer patch: the next frame paints the whole frame, as after a rebuilt layer.
    patched: bool,
}

impl Fast {
    pub fn new() -> Self {
        Self {
            fb: Framebuffer::new(1, 1),
            still: Vec::new(),
            layer_for: None,
            layered: false,
            ring: Vec::new(),
            xs: Vec::new(),
            qx: Vec::new(),
            dd: Vec::new(),
            font: FontId::DEFAULT,
            batch: Scene::new(),
            pts: Vec::new(),
            layer_scene: Scene::new(),
            layer_marks: Vec::new(),
            layer_shape: None,
            patched: false,
        }
    }

    /// Whether the layer is valid for this key, scale and size, so it need not be painted again.
    pub fn layer_ready(&self, key: u64, scale: f32, w: usize, h: usize) -> bool {
        self.layer_for == Some((key, w, h, scale.to_bits()))
    }

    /// Keeps `scene`, with the start of each of its parts in `marks`, as the scene the layer in `still` was
    /// painted from, for the shape (structure key, size, scale) it was painted for.
    #[allow(clippy::too_many_arguments)]
    pub fn keep_layer(&mut self, shape: u64, scale: f32, w: usize, h: usize, scene: Scene, marks: Vec<usize>) {
        self.layer_shape = Some((shape, w, h, scale.to_bits()));
        self.layer_scene = scene;
        self.layer_marks = marks;
    }

    /// Repaints only the parts of the layer that `scene` changes, when the layer was painted for the same shape,
    /// size and scale: true, and the layer is for `key`. False leaves the layer as it was: paint it whole.
    #[allow(clippy::too_many_arguments)]
    pub fn layer_patch(&mut self, shape: u64, key: u64, scale: f32, w: usize, h: usize, scene: &Scene, marks: &[usize]) -> bool {
        if self.layer_shape != Some((shape, w, h, scale.to_bits())) || (self.fb.width, self.fb.height) != (w, h) {
            return false;
        }
        let _paint = PAINT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // SceneCanvas::begin: the scale this layer is replayed at, set as the canvas would set it.
        draw::set_knob_scale(scale);
        hardware::set_device_scale(scale);
        let Some(rects) = self.layer_changes(scale, w, h, scene, marks) else {
            return false;
        };
        self.paint_layer_rects(&rects, scene, scale);
        self.patched = true;
        self.layer_for = Some((key, w, h, scale.to_bits()));
        true
    }

    /// The pixel rectangles where `scene` paints differently from the layer's scene. Both have the same parts (their
    /// starts are in `marks`): a part that is the same in both is skipped; in a part that differs, the commands alike
    /// at its start and at its end are skipped, and the rest are bounded. `None` when a full repaint is cheaper, or a
    /// changed command has no bound.
    fn layer_changes(&self, scale: f32, w: usize, h: usize, scene: &Scene, marks: &[usize]) -> Option<Vec<PixelRect>> {
        if self.layer_marks.len() != marks.len() {
            return None;
        }
        let (old, new) = (&self.layer_scene.cmds, &scene.cmds);
        let mut out: Vec<PixelRect> = Vec::new();
        for (i, &o0) in self.layer_marks.iter().enumerate() {
            let o1 = self.layer_marks.get(i + 1).copied().unwrap_or(old.len());
            let (n0, n1) = (marks[i], marks.get(i + 1).copied().unwrap_or(new.len()));
            if o0 > o1 || n0 > n1 || o1 > old.len() || n1 > new.len() {
                return None;
            }
            part_changes(&old[o0..o1], &new[n0..n1], scale, w, h, &mut out)?;
        }
        join_near(&mut out, LAYER_GAP);
        finish(out, w, h, MAX_PIXEL_RECTS, LAYER_SHARE)
    }

    /// Repaints `rects` of the layer in `still` from `scene`: each rectangle starts from the clear colour and gets the
    /// commands whose box reaches it, painted inside it as `SceneCanvas` paints the whole layer.
    fn paint_layer_rects(&mut self, rects: &[PixelRect], scene: &Scene, s: f32) {
        // The layer is painted in `fb`, which is swapped with `still` for the time, and swapped back at the end.
        std::mem::swap(&mut self.fb.pixels, &mut self.still);
        let (width, height) = (self.fb.width, self.fb.height);
        // A command with no bound is always kept: it may reach a rectangle.
        let boxes: Vec<Option<[f32; 4]>> = scene.cmds.iter().map(|c| cmd_box(c, s)).collect();
        for &(x0, y0, x1, y1) in rects {
            for y in y0..y1 {
                let row = y * width;
                self.fb.pixels[row + x0..row + x1].fill(LAYER_CLEAR);
            }
            self.ring.clear();
            for y in y0.saturating_sub(1)..(y1 + 1).min(height) {
                for x in x0.saturating_sub(1)..(x1 + 1).min(width) {
                    if x < x0 || x >= x1 || y < y0 || y >= y1 {
                        self.ring.push((y * width + x, self.fb.pixels[y * width + x]));
                    }
                }
            }
            let mut cmds: Vec<Cmd> = Vec::new();
            for (c, b) in scene.cmds.iter().zip(&boxes) {
                if b.is_none_or(|b| hits(b, (x0, y0, x1, y1))) {
                    cmds.push(c.clone());
                }
            }
            self.run(&cmds, s, [x0, x1, y0, y1], Some(&clip_cmd((x0, y0, x1, y1), s)));
            for &(i, v) in &self.ring {
                self.fb.pixels[i] = v;
            }
        }
        std::mem::swap(&mut self.fb.pixels, &mut self.still);
    }

    /// The frame, with `live` drawn over the layer. `layer` holds the layer's pixels when it was painted
    /// for this frame (because `layer_ready` was false); `damage` is what changed since the last frame.
    pub fn frame(
        &mut self,
        key: u64,
        scale: f32,
        layer: Option<&[u32]>,
        live: Scene,
        damage: Option<&[DamageRect]>,
    ) -> Frame<'_> {
        let _paint = PAINT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (s, w, h) = frame_size(scale);
        // SceneCanvas::begin: the scale this frame is drawn at, for whatever reads it next.
        draw::set_knob_scale(s);
        hardware::set_device_scale(s);
        if (self.fb.width, self.fb.height) != (w, h) {
            self.fb = Framebuffer::new(w, h);
            self.xs = (0..w).map(|x| x as f32 + 0.5).collect();
            self.dd = vec![f32::MAX; w];
        }
        let rebuilt = layer.is_some();
        if let Some(px) = layer {
            self.layered = false;
            self.still.clear();
            self.still.extend_from_slice(px);
            self.fb.pixels.copy_from_slice(px);
            self.layer_for = Some((key, w, h, s.to_bits()));
        }
        // A rebuilt or patched layer paints the whole frame, as a rebuilt layer always did; damage alone repaints
        // only its rectangles.
        let patched = std::mem::take(&mut self.patched);
        let whole = rebuilt || patched;
        let partial = match damage {
            Some(rects) if !whole && self.layered => pixel_rects(rects, s, w, h),
            _ => None,
        };
        match partial {
            Some(rects) => {
                if !rects.is_empty() {
                    self.paint_rects(&rects, &live, s);
                }
            }
            None => {
                if !rebuilt {
                    self.fb.pixels.copy_from_slice(&self.still);
                }
                self.run(&live.cmds, s, [0, w, 0, h], None);
            }
        }
        self.layered = true;
        Frame::new(&self.fb.pixels, w, h)
    }

    /// Restores the layer under each rectangle and replays `live` inside it, as `SceneCanvas::replay_in`.
    fn paint_rects(&mut self, rects: &[PixelRect], live: &Scene, s: f32) {
        let (width, height) = (self.fb.width, self.fb.height);
        for &(x0, y0, x1, y1) in rects {
            for y in y0..y1 {
                let row = y * width;
                self.fb.pixels[row + x0..row + x1].copy_from_slice(&self.still[row + x0..row + x1]);
            }
            self.ring.clear();
            for y in y0.saturating_sub(1)..(y1 + 1).min(height) {
                for x in x0.saturating_sub(1)..(x1 + 1).min(width) {
                    if x < x0 || x >= x1 || y < y0 || y >= y1 {
                        self.ring
                            .push((y * width + x, self.fb.pixels[y * width + x]));
                    }
                }
            }
            self.run(
                &live.cmds,
                s,
                [x0, x1, y0, y1],
                Some(&clip_cmd((x0, y0, x1, y1), s)),
            );
            for &(i, v) in &self.ring {
                self.fb.pixels[i] = v;
            }
        }
    }

    /// Paints `cmds` over `region` (x0, x1, y0, y1): curves and rectangles here, the rest through
    /// `Framebuffer::replay`. `clip` is the damage clip around the region, if there is one.
    fn run(&mut self, cmds: &[Cmd], s: f32, region: [usize; 4], clip: Option<&Cmd>) {
        self.font = FontId::DEFAULT;
        let mut clips = 0usize;
        let mut i = 0;
        while i < cmds.len() {
            match &cmds[i] {
                Cmd::StrokePoly {
                    pts,
                    color,
                    width,
                    closed: false,
                } if clips == 0
                    && pts.len() >= 2
                    && width.is_finite()
                    && pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) =>
                {
                    self.flush(s, clip);
                    let mut scaled = std::mem::take(&mut self.pts);
                    scaled.clear();
                    scaled.extend(pts.iter().map(|p| p.mul(s)));
                    self.stroke(&scaled, *color, *width, s, region);
                    self.pts = scaled;
                    i += 1;
                }
                Cmd::FillRect {
                    rect, top, bottom, ..
                } if clips == 0 && top == bottom && finite(rect) => {
                    self.flush(s, clip);
                    let color = *top;
                    let mut j = i + 1;
                    while j < cmds.len() {
                        match &cmds[j] {
                            Cmd::FillRect {
                                rect: r,
                                top: t,
                                bottom: b,
                                ..
                            } if *t == color && t == b && finite(r) => j += 1,
                            _ => break,
                        }
                    }
                    let (col, alpha, word) = (rgb(color), color.alpha_f(), color.0 & 0x00ff_ffff);
                    if alpha > 0.0 {
                        for c in &cmds[i..j] {
                            if let Cmd::FillRect { rect, .. } = c {
                                self.fill_px(*rect, 0.0, col, alpha, word, s, region);
                            }
                        }
                    }
                    i = j;
                }
                Cmd::FillRoundRect {
                    rect,
                    radius,
                    top,
                    bottom,
                    vertical,
                } if clips == 0 && finite(rect) && radius.is_finite() => {
                    self.flush(s, clip);
                    if top == bottom {
                        self.fill(*rect, *radius, *top, s, region);
                    } else {
                        let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
                        let fill = Fill::grad(*top, *bottom, *vertical, x, y, w, h);
                        let (cx, cy, hx, hy, r) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5, *radius * s);
                        if let Some(span) = self.span([x, y, x + w, y + h], region) {
                            let width = self.fb.width;
                            draw_pixels(&mut self.fb.pixels, width, span, |px, py| sd_round(px, py, cx, cy, hx, hy, r), &fill);
                        }
                    }
                    i += 1;
                }
                Cmd::StrokeRoundRect { rect, radius, color, width }
                    if clips == 0 && finite(rect) && radius.is_finite() && width.is_finite() =>
                {
                    self.flush(s, clip);
                    let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
                    let hw = half_width(*width, s);
                    let (cx, cy, hx, hy, r) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5, *radius * s);
                    let bb = [x - hw, y - hw, x + w + hw, y + h + hw];
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| sd_round(px, py, cx, cy, hx, hy, r).abs() - hw,
                            &Fill::Solid(*color),
                        );
                    }
                    i += 1;
                }
                Cmd::FillEllipse { rect, top, bottom, diagonal } if clips == 0 && finite(rect) => {
                    self.flush(s, clip);
                    let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
                    let fill = Fill::grad(*top, *bottom, !*diagonal, x, y, w, h);
                    let (cx, cy, a, b) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
                    if let Some(span) = self.span([x, y, x + w, y + h], region) {
                        let width_px = self.fb.width;
                        draw_pixels(&mut self.fb.pixels, width_px, span, |px, py| sd_ellipse(px, py, cx, cy, a, b), &fill);
                    }
                    i += 1;
                }
                Cmd::StrokeEllipse { rect, color, width } if clips == 0 && finite(rect) && width.is_finite() => {
                    self.flush(s, clip);
                    let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
                    let hw = half_width(*width, s);
                    let (cx, cy, a, b) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
                    let bb = [x - hw, y - hw, x + w + hw, y + h + hw];
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| sd_ellipse(px, py, cx, cy, a, b).abs() - hw,
                            &Fill::Solid(*color),
                        );
                    }
                    i += 1;
                }
                Cmd::FillRect { rect, top, bottom, vertical } if clips == 0 && top != bottom && finite(rect) => {
                    self.flush(s, clip);
                    let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
                    let fill = Fill::grad(*top, *bottom, *vertical, x, y, w, h);
                    let (cx, cy, hx, hy) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
                    if let Some(span) = self.span([x, y, x + w, y + h], region) {
                        let width_px = self.fb.width;
                        draw_pixels(&mut self.fb.pixels, width_px, span, |px, py| sd_round(px, py, cx, cy, hx, hy, 0.0), &fill);
                    }
                    i += 1;
                }
                Cmd::Line { a, b, color, width }
                    if clips == 0
                        && a.x.is_finite()
                        && a.y.is_finite()
                        && b.x.is_finite()
                        && b.y.is_finite()
                        && width.is_finite() =>
                {
                    self.flush(s, clip);
                    let (a, b) = (a.mul(s), b.mul(s));
                    let hw = half_width(*width, s);
                    let bb = points_box(&[a, b]);
                    let bb = [bb[0] - hw, bb[1] - hw, bb[2] + hw, bb[3] + hw];
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| seg_dist(px, py, a, b) - hw,
                            &Fill::Solid(*color),
                        );
                    }
                    i += 1;
                }
                Cmd::FillPoly { pts, top, bottom, diagonal }
                    if clips == 0 && pts.len() >= 3 && pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) =>
                {
                    self.flush(s, clip);
                    let mut scaled = std::mem::take(&mut self.pts);
                    scaled.clear();
                    scaled.extend(pts.iter().map(|p| p.mul(s)));
                    let bb = points_box(&scaled);
                    let fill = Fill::grad(*top, *bottom, !*diagonal, bb[0], bb[1], bb[2] - bb[0], bb[3] - bb[1]);
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| poly_signed(&scaled, px, py),
                            &fill,
                        );
                    }
                    self.pts = scaled;
                    i += 1;
                }
                Cmd::StrokePoly { pts, color, width, closed: true }
                    if clips == 0
                        && pts.len() >= 2
                        && width.is_finite()
                        && pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) =>
                {
                    self.flush(s, clip);
                    let mut scaled = std::mem::take(&mut self.pts);
                    scaled.clear();
                    scaled.extend(pts.iter().map(|p| p.mul(s)));
                    let hw = half_width(*width, s);
                    let bb = points_box(&scaled);
                    let bb = [bb[0] - hw, bb[1] - hw, bb[2] + hw, bb[3] + hw];
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| poly_dist(&scaled, true, px, py) - hw,
                            &Fill::Solid(*color),
                        );
                    }
                    self.pts = scaled;
                    i += 1;
                }
                Cmd::StrokeArc { center, radius, from, to, color, width }
                    if clips == 0
                        && center.x.is_finite()
                        && center.y.is_finite()
                        && radius.is_finite()
                        && from.is_finite()
                        && to.is_finite()
                        && width.is_finite() =>
                {
                    self.flush(s, clip);
                    let (from, to) = (*from, *to);
                    let (c, r) = (center.mul(s), *radius * s);
                    let steps = (((to - from).abs() * r / 2.0).ceil() as usize).clamp(4, 512);
                    let mut scaled = std::mem::take(&mut self.pts);
                    scaled.clear();
                    scaled.extend((0..=steps).map(|i| {
                        let a = from + (to - from) * i as f32 / steps as f32;
                        Point::new(c.x + r * a.cos(), c.y + r * a.sin())
                    }));
                    let hw = half_width(*width, s);
                    let bb = points_box(&scaled);
                    let bb = [bb[0] - hw, bb[1] - hw, bb[2] + hw, bb[3] + hw];
                    if let Some(span) = self.span(bb, region) {
                        let width_px = self.fb.width;
                        draw_pixels(
                            &mut self.fb.pixels,
                            width_px,
                            span,
                            |px, py| poly_dist(&scaled, false, px, py) - hw,
                            &Fill::Solid(*color),
                        );
                    }
                    self.pts = scaled;
                    i += 1;
                }
                Cmd::Shadow { shape, sigma, color } if clips == 0 && finite_shape(*shape) && sigma.is_finite() => {
                    self.flush(s, clip);
                    let sh = Sdf::new(*shape, s);
                    let sg = (*sigma * s).max(0.3);
                    let k = std::f32::consts::FRAC_1_SQRT_2 / sg;
                    if let Some(span) = self.span(sh.bb(sg * 3.5), region) {
                        let width_px = self.fb.width;
                        shade_pixels(&mut self.fb.pixels, width_px, span, |dst, px, py, cc| {
                            darken(dst, *color, 0.5 * erfc(sh.dist(px, py) * k) * cc);
                        });
                    }
                    i += 1;
                }
                other => {
                    let keep = match other {
                        Cmd::ClipRound { .. } => {
                            clips += 1;
                            true
                        }
                        Cmd::PopClip => {
                            if clips == 0 {
                                false
                            } else {
                                clips -= 1;
                                true
                            }
                        }
                        Cmd::Font(f) => {
                            self.font = *f;
                            true
                        }
                        _ => true,
                    };
                    if keep {
                        self.push(other.clone());
                    }
                    i += 1;
                }
            }
        }
        self.flush(s, clip);
    }

    /// Queues a command for `Framebuffer::replay`, first giving the replay the font in effect.
    fn push(&mut self, cmd: Cmd) {
        if self.batch.cmds.is_empty()
            && self.font != FontId::DEFAULT
            && !matches!(cmd, Cmd::Font(_))
        {
            self.batch.cmds.push(Cmd::Font(self.font));
        }
        self.batch.cmds.push(cmd);
    }

    /// Hands the queued commands to `Framebuffer::replay`, inside `clip` when there is one.
    fn flush(&mut self, s: f32, clip: Option<&Cmd>) {
        if self.batch.cmds.is_empty() {
            return;
        }
        if let Some(clip) = clip {
            self.batch.cmds.insert(0, clip.clone());
            self.batch.cmds.push(Cmd::PopClip);
        }
        self.fb.replay(&self.batch, s);
        self.batch.cmds.clear();
    }

    /// The pixels the SDK's loops visit for the device box `bb`, cut to `region`; `None` when there are none.
    fn span(&self, bb: [f32; 4], region: [usize; 4]) -> Option<[usize; 4]> {
        let (x0, x1, y0, y1) = draw_range(bb, self.fb.width, self.fb.height);
        let span = [
            x0.max(region[0]),
            x1.min(region[1]),
            y0.max(region[2]),
            y1.min(region[3]),
        ];
        (span[0] < span[1] && span[2] < span[3]).then_some(span)
    }

    /// An open polyline in device pixels (`pts` already scaled), as the SDK's `poly_dist(..) - hw` per pixel.
    /// The least squared distance is taken and square-rooted once: sqrt is monotone, so this is the same value.
    fn stroke(&mut self, pts: &[Point], color: Color, width: f32, s: f32, region: [usize; 4]) {
        let hw = half_width(width, s);
        let [bx0, by0, bx1, by1] = points_box(pts);
        let Some([x0, x1, y0, y1]) = self.span([bx0 - hw, by0 - hw, bx1 + hw, by1 + hw], region)
        else {
            return;
        };
        // A pixel centre farther than hw + 0.5 from a segment is uncovered; the 0.1 px beyond that covers rounding.
        let reach = hw + 0.6;
        // A squared distance this large has a root past hw + 0.5, so the pixel is uncovered.
        let far = (hw + 0.51) * (hw + 0.51);
        let (col, alpha) = (rgb(color), color.alpha_f());
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let (mut lo, mut hi) = (x1, x0);
            for seg in pts.windows(2) {
                let (a, b) = (seg[0], seg[1]);
                if py < a.y.min(b.y) - reach || py > a.y.max(b.y) + reach {
                    continue;
                }
                // Pixel columns whose centres lie within reach of the segment's x extent.
                let xa = ((a.x.min(b.x) - reach).floor().max(x0 as f32) as usize).min(x1);
                let xb = ((a.x.max(b.x) + reach).ceil().min(x1 as f32).max(0.0) as usize).max(xa);
                if xa >= xb {
                    continue;
                }
                lo = lo.min(xa);
                hi = hi.max(xb);
                let (vx, vy) = (b.x - a.x, b.y - a.y);
                let l2 = vx * vx + vy * vy;
                let wy = py - a.y;
                let wyvy = wy * vy;
                for (d2, &px) in self.dd[xa..xb].iter_mut().zip(&self.xs[xa..xb]) {
                    // The SDK's projection t, clamped to [0, 1]: when the clamp decides, t is exactly 0 or 1.
                    let wx = px - a.x;
                    let num = wx * vx + wyvy;
                    let (dx, dy) = if l2 <= 0.0 || num <= 0.0 {
                        (wx, wy)
                    } else if num >= l2 {
                        (wx - vx, wy - vy)
                    } else {
                        let t = num / l2;
                        (wx - vx * t, wy - vy * t)
                    };
                    *d2 = d2.min(dx * dx + dy * dy);
                }
            }
            if lo >= hi {
                continue;
            }
            let row = y * self.fb.width;
            for x in lo..hi {
                let v = self.dd[x];
                self.dd[x] = f32::MAX;
                if v >= far {
                    continue;
                }
                let d = v.sqrt() - hw;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend(&mut self.fb.pixels[row + x], col, alpha * cov);
                }
            }
        }
    }

    /// A rectangle of one colour, `radius` in scene units, as the SDK's `sd_round` per pixel. The
    /// damage clip reaches 0.01 px past the rectangle, so inside a region its coverage is exactly 1.
    fn fill(&mut self, rect: Rect, radius: f32, color: Color, s: f32, region: [usize; 4]) {
        let (col, alpha, word) = (rgb(color), color.alpha_f(), color.0 & 0x00ff_ffff);
        self.fill_px(rect, radius, col, alpha, word, s, region);
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_px(
        &mut self,
        rect: Rect,
        radius: f32,
        col: [f32; 3],
        alpha: f32,
        word: u32,
        s: f32,
        region: [usize; 4],
    ) {
        let (x, y, w, h) = (rect.x * s, rect.y * s, rect.w * s, rect.h * s);
        let (cx, cy, hx, hy) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
        let r = (radius * s).min(hx).min(hy).max(0.0);
        let Some([x0, x1, y0, y1]) = self.span([x, y, x + w, y + h], region) else {
            return;
        };
        if alpha <= 0.0 {
            return;
        }
        if r == 0.0 {
            self.fill_box(x0, x1, y0, y1, x, y, w, h, cx, cy, hx, hy, col, alpha, word);
            return;
        }
        self.qx.clear();
        self.qx
            .extend(self.xs[x0..x1].iter().map(|px| (px - cx).abs() - (hx - r)));
        let n = self.qx.len();
        // qx falls then rises across the columns (V-shaped), so the columns whose pixels are inside the
        // box form one run around the least value, and bisection on each side finds it.
        let m = (0..n)
            .min_by(|&a, &b| self.qx[a].total_cmp(&self.qx[b]))
            .unwrap_or(0);
        let qxs = &self.qx;
        for yi in y0..y1 {
            let qy = ((yi as f32 + 0.5) - cy).abs() - (hy - r);
            let start = yi * self.fb.width + x0;
            let row = &mut self.fb.pixels[start..start + n];
            let inside = |k: usize| {
                let q = qxs[k];
                q <= 0.0 && qy <= 0.0 && q.max(qy) - r <= -0.5
            };
            // Inside the box the coverage is exactly 1: an opaque run is a plain fill.
            let (mut a, mut b) = (0, 0);
            if alpha == 1.0 && inside(m) {
                let (mut lo, mut hi) = (0, m);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if inside(mid) {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                a = lo;
                let (mut lo, mut hi) = (m + 1, n);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if inside(mid) {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                b = lo;
                row[a..b].fill(word);
            }
            for k in (0..a).chain(b..n) {
                cover(&mut row[k], qxs[k], qy, r, col, alpha, word);
            }
        }
    }

    /// A sharp-cornered rectangle (`r == 0`): cut to the columns and rows with nonzero coverage, fill the
    /// columns at least half a pixel inside in one go (also for a see-through colour), and cover only the
    /// ragged edge.
    #[allow(clippy::too_many_arguments)]
    fn fill_box(
        &mut self,
        x0: usize,
        x1: usize,
        y0: usize,
        y1: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        cx: f32,
        cy: f32,
        hx: f32,
        hy: f32,
        col: [f32; 3],
        alpha: f32,
        word: u32,
    ) {
        // A box on whole device pixels covers its pixels exactly once: no edge work at all.
        let whole = |v: f32| v.is_finite() && v.fract() == 0.0;
        if whole(x)
            && whole(y)
            && whole(w)
            && whole(h)
            && w > 0.0
            && h > 0.0
            && x >= 0.0
            && y >= 0.0
            && x + w <= self.fb.width as f32
            && y + h <= self.fb.height as f32
        {
            let (ax0, ay0) = (x as usize, y as usize);
            let (ax1, ay1) = ((x + w) as usize, (y + h) as usize);
            let (lx0, rx) = (ax0.max(x0), ax1.min(x1));
            let (ly0, ry) = (ay0.max(y0), ay1.min(y1));
            if lx0 < rx {
                for yi in ly0..ry {
                    let (start, end) = (yi * self.fb.width + lx0, yi * self.fb.width + rx);
                    let row = &mut self.fb.pixels[start..end];
                    if alpha == 1.0 {
                        row.fill(word);
                    } else if rx - lx0 == 1 {
                        blend_px(&mut row[0], col, alpha);
                    } else {
                        blend_const(row, col, alpha);
                    }
                }
            }
            return;
        }
        let mut lo = x0;
        let mut hi = x1;
        while lo < hi && (self.xs[lo] - cx).abs() - hx >= 0.5 {
            lo += 1;
        }
        while hi > lo && (self.xs[hi - 1] - cx).abs() - hx >= 0.5 {
            hi -= 1;
        }
        if lo >= hi {
            return;
        }
        self.qx.clear();
        self.qx
            .extend(self.xs[lo..hi].iter().map(|px| (px - cx).abs() - hx));
        let n = self.qx.len();
        let (mut ia, mut ib) = (0, 0);
        for (k, &q) in self.qx.iter().enumerate() {
            if q <= -0.5 {
                if ib == 0 {
                    ia = k;
                }
                ib = k + 1;
            }
        }
        let qxs = &self.qx;
        for yi in y0..y1 {
            let qy = ((yi as f32 + 0.5) - cy).abs() - hy;
            if qy >= 0.5 {
                continue;
            }
            let (start, end) = (yi * self.fb.width + lo, yi * self.fb.width + hi);
            let row = &mut self.fb.pixels[start..end];
            if qy.is_nan() {
                for k in 0..n {
                    cover(&mut row[k], qxs[k], qy, 0.0, col, alpha, word);
                }
                continue;
            }
            if qy <= -0.5 {
                if ib > ia {
                    if alpha == 1.0 {
                        row[ia..ib].fill(word);
                    } else if ib - ia == 1 {
                        blend_px(&mut row[ia], col, alpha);
                    } else {
                        blend_const(&mut row[ia..ib], col, alpha);
                    }
                }
                for k in (0..ia).chain(ib..n) {
                    cover(&mut row[k], qxs[k], qy, 0.0, col, alpha, word);
                }
            } else {
                if ib > ia {
                    let cov = (0.5 - qy).clamp(0.0, 1.0);
                    let a = alpha * cov;
                    if a > 0.0 {
                        if ib - ia == 1 {
                            blend_px(&mut row[ia], col, a);
                        } else {
                            blend_const(&mut row[ia..ib], col, a);
                        }
                    }
                }
                for k in (0..ia).chain(ib..n) {
                    cover(&mut row[k], qxs[k], qy, 0.0, col, alpha, word);
                }
            }
        }
    }
}

/// One pixel of a rectangle or rounded rectangle: the SDK's `sd_round` coverage, then its blend.
#[inline(always)]
fn cover(p: &mut u32, qx: f32, qy: f32, r: f32, col: [f32; 3], alpha: f32, word: u32) {
    // Both offsets inside the box: the SDK's root is +0, so its distance is max(qx, qy) - r.
    let d = if qx <= 0.0 && qy <= 0.0 {
        qx.max(qy) - r
    } else {
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
    };
    let cov = (0.5 - d).clamp(0.0, 1.0);
    if cov == 1.0 && alpha == 1.0 {
        *p = word;
    } else if cov > 0.0 {
        blend(p, col, alpha * cov);
    }
}

/// `damage` in device pixels: rounded outwards, cut to the frame, merged where they touch. `None` when a
/// full repaint is cheaper: a rectangle is not finite, there are many, or they cover most of the frame.
fn pixel_rects(
    damage: &[DamageRect],
    scale: f32,
    width: usize,
    height: usize,
) -> Option<Vec<PixelRect>> {
    let mut out: Vec<PixelRect> = Vec::new();
    for d in damage {
        if !d.is_finite() {
            return None;
        }
        let x0 = (d.x * scale).floor().clamp(0.0, width as f32) as usize;
        let y0 = (d.y * scale).floor().clamp(0.0, height as f32) as usize;
        let x1 = ((d.x + d.w) * scale).ceil().clamp(0.0, width as f32) as usize;
        let y1 = ((d.y + d.h) * scale).ceil().clamp(0.0, height as f32) as usize;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        merge(&mut out, (x0, y0, x1, y1));
    }
    finish(out, width, height, MAX_PIXEL_RECTS, FULL_SHARE)
}

/// Adds to `out` the pixel rectangles where the command lists `a` and `b` paint differently. The commands alike at
/// the start and at the end are skipped; the rest are bounded. `None` when a changed command has no bound.
fn part_changes(a: &[Cmd], b: &[Cmd], scale: f32, width: usize, height: usize, out: &mut Vec<PixelRect>) -> Option<()> {
    let head = a.iter().zip(b).take_while(|(x, y)| same(x, y)).count();
    if head == a.len() && head == b.len() {
        return Some(());
    }
    let room = a.len().min(b.len()) - head;
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take(room).take_while(|(x, y)| same(x, y)).count();
    for c in a[head..a.len() - tail].iter().chain(&b[head..b.len() - tail]) {
        if let Some(r) = box_pixels(cmd_box(c, scale)?, width, height) {
            merge(out, r);
        }
    }
    Some(())
}

/// Adds `r` to `out`, as one rectangle with every rectangle it touches.
fn merge(out: &mut Vec<PixelRect>, mut r: PixelRect) {
    while let Some(i) = out
        .iter()
        .position(|o| r.0 <= o.2 && o.0 <= r.2 && r.1 <= o.3 && o.1 <= r.3)
    {
        let o = out.swap_remove(i);
        r = (r.0.min(o.0), r.1.min(o.1), r.2.max(o.2), r.3.max(o.3));
    }
    out.push(r);
}

/// Joins rectangles that touch or are within `gap` device pixels of each other.
fn join_near(out: &mut Vec<PixelRect>, gap: usize) {
    loop {
        let mut joined = false;
        'scan: for i in 0..out.len() {
            for j in i + 1..out.len() {
                let (a, b) = (out[i], out[j]);
                if a.0 <= b.2.saturating_add(gap)
                    && b.0 <= a.2.saturating_add(gap)
                    && a.1 <= b.3.saturating_add(gap)
                    && b.1 <= a.3.saturating_add(gap)
                {
                    out[i] = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3));
                    out.swap_remove(j);
                    joined = true;
                    break 'scan;
                }
            }
        }
        if !joined {
            break;
        }
    }
}

/// `out` as a frame repaints it: `None` when there are more than `max_rects` of them, or they cover more than
/// `share` of the frame (a full repaint is cheaper). Otherwise sorted, so the same damage always paints the same way.
fn finish(mut out: Vec<PixelRect>, width: usize, height: usize, max_rects: usize, share: f64) -> Option<Vec<PixelRect>> {
    let area: usize = out.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum();
    if out.len() > max_rects || area as f64 > share * (width * height) as f64 {
        return None;
    }
    out.sort_unstable();
    Some(out)
}

/// The pixels a device box can reach, rounded outwards and cut to the frame; `None` when there are none.
fn box_pixels(b: [f32; 4], width: usize, height: usize) -> Option<PixelRect> {
    let x0 = b[0].floor().clamp(0.0, width as f32) as usize;
    let y0 = b[1].floor().clamp(0.0, height as f32) as usize;
    let x1 = b[2].ceil().clamp(0.0, width as f32) as usize;
    let y1 = b[3].ceil().clamp(0.0, height as f32) as usize;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Whether a device box reaches any pixel of `r`.
fn hits(b: [f32; 4], r: PixelRect) -> bool {
    b[0] < r.2 as f32 && b[2] > r.0 as f32 && b[1] < r.3 as f32 && b[3] > r.1 as f32
}

/// The device box that bounds what `c` paints at scale `s`: its geometry, grown by the stroke half width and by the
/// reach of anti-aliasing, shadows and glyphs. `None` for a command without such a bound, or with a number not finite.
fn cmd_box(c: &Cmd, s: f32) -> Option<[f32; 4]> {
    let finite = |v: &[f32]| v.iter().all(|x| x.is_finite());
    // The SDK's half width of a stroke, plus the anti-aliasing reach.
    let reach = |w: f32| (w * s).max(1.0) * 0.5 + BOX_SLACK;
    let rect = |r: &Rect, pad: f32| {
        let (x0, x1) = (r.x.min(r.x + r.w), r.x.max(r.x + r.w));
        let (y0, y1) = (r.y.min(r.y + r.h), r.y.max(r.y + r.h));
        [x0 * s - pad, y0 * s - pad, x1 * s + pad, y1 * s + pad]
    };
    let poly = |p: &[Point], pad: f32| -> Option<[f32; 4]> {
        if p.is_empty() {
            return Some([0.0; 4]);
        }
        if !p.iter().all(|q| finite(&[q.x, q.y])) {
            return None;
        }
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for q in p {
            b = [b[0].min(q.x * s), b[1].min(q.y * s), b[2].max(q.x * s), b[3].max(q.y * s)];
        }
        Some([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
    };
    match c {
        Cmd::FillRect { rect: r, .. } | Cmd::FillRoundRect { rect: r, .. } | Cmd::FillEllipse { rect: r, .. } => {
            finite(&[r.x, r.y, r.w, r.h]).then(|| rect(r, BOX_SLACK))
        }
        Cmd::StrokeRoundRect { rect: r, width, .. } | Cmd::StrokeEllipse { rect: r, width, .. } => {
            finite(&[r.x, r.y, r.w, r.h, *width]).then(|| rect(r, reach(*width)))
        }
        Cmd::Line { a, b, width, .. } => poly(&[*a, *b], reach(*width)),
        Cmd::FillPoly { pts, .. } => poly(pts, BOX_SLACK),
        Cmd::StrokePoly { pts, width, .. } => poly(pts, reach(*width)),
        Cmd::StrokeArc { center, radius, width, .. } => {
            let d = radius * s + reach(*width);
            finite(&[center.x, center.y, d]).then_some([
                center.x * s - d,
                center.y * s - d,
                center.x * s + d,
                center.y * s + d,
            ])
        }
        Cmd::Shadow { shape, sigma, .. } => {
            let r = shape.rect();
            finite(&[r.x, r.y, r.w, r.h, *sigma]).then(|| rect(&r, (sigma * s).max(0.3) * 3.5 + BOX_SLACK))
        }
        Cmd::Text { at, text, size, center, .. } => {
            if !finite(&[at.x, at.y, *size]) {
                return None;
            }
            // The line's advance as the framebuffer lays it out (the same layout, so the same width), with room for
            // overhang and rounding. The glyphs reach about 1.2 em above the baseline and 0.6 em below it.
            let px = goodlookindri_shell::text::quantise(size * s);
            let total = goodlookindri_shell::text::width(text, size * s);
            let m = 0.3 * px + 3.0;
            let x0 = if *center { at.x * s - total * 0.5 } else { at.x * s };
            let base = at.y * s + px * goodlookindri_shell::text::MIDDLE;
            Some([x0 - m, base - 1.25 * px - 3.0, x0 + total + m, base + 0.75 * px + 3.0])
        }
        _ => None,
    }
}

/// Whether two commands paint the same. Numbers are compared by their bits, so -0.0 and 0.0 differ.
fn same(a: &Cmd, b: &Cmd) -> bool {
    let f = |x: f32, y: f32| x.to_bits() == y.to_bits();
    let r = |x: &Rect, y: &Rect| f(x.x, y.x) && f(x.y, y.y) && f(x.w, y.w) && f(x.h, y.h);
    let p = |x: &Point, y: &Point| f(x.x, y.x) && f(x.y, y.y);
    let pts = |x: &[Point], y: &[Point]| x.len() == y.len() && x.iter().zip(y).all(|(u, v)| p(u, v));
    let shape = |x: &Shape, y: &Shape| match (x, y) {
        (Shape::Ellipse(u), Shape::Ellipse(v)) => r(u, v),
        (Shape::Round(u, k), Shape::Round(v, l)) => r(u, v) && f(*k, *l),
        _ => false,
    };
    match (a, b) {
        (
            Cmd::FillEllipse { rect: u, top: t, bottom: m, diagonal: d },
            Cmd::FillEllipse { rect: v, top: t2, bottom: m2, diagonal: d2 },
        ) => r(u, v) && t == t2 && m == m2 && d == d2,
        (Cmd::StrokeEllipse { rect: u, color: c, width: w }, Cmd::StrokeEllipse { rect: v, color: c2, width: w2 }) => {
            r(u, v) && c == c2 && f(*w, *w2)
        }
        (
            Cmd::FillRoundRect { rect: u, radius: k, top: t, bottom: m, vertical: e },
            Cmd::FillRoundRect { rect: v, radius: k2, top: t2, bottom: m2, vertical: e2 },
        ) => r(u, v) && f(*k, *k2) && t == t2 && m == m2 && e == e2,
        (
            Cmd::StrokeRoundRect { rect: u, radius: k, color: c, width: w },
            Cmd::StrokeRoundRect { rect: v, radius: k2, color: c2, width: w2 },
        ) => r(u, v) && f(*k, *k2) && c == c2 && f(*w, *w2),
        (Cmd::FillRect { rect: u, top: t, bottom: m, vertical: e }, Cmd::FillRect { rect: v, top: t2, bottom: m2, vertical: e2 }) => {
            r(u, v) && t == t2 && m == m2 && e == e2
        }
        (Cmd::Line { a: p1, b: q1, color: c, width: w }, Cmd::Line { a: p2, b: q2, color: c2, width: w2 }) => {
            p(p1, p2) && p(q1, q2) && c == c2 && f(*w, *w2)
        }
        (
            Cmd::FillPoly { pts: u, top: t, bottom: m, diagonal: d },
            Cmd::FillPoly { pts: v, top: t2, bottom: m2, diagonal: d2 },
        ) => pts(u, v) && t == t2 && m == m2 && d == d2,
        (
            Cmd::StrokePoly { pts: u, color: c, width: w, closed: k },
            Cmd::StrokePoly { pts: v, color: c2, width: w2, closed: k2 },
        ) => pts(u, v) && c == c2 && f(*w, *w2) && k == k2,
        (
            Cmd::StrokeArc { center: u, radius: k, from: g, to: h, color: c, width: w },
            Cmd::StrokeArc { center: v, radius: k2, from: g2, to: h2, color: c2, width: w2 },
        ) => p(u, v) && f(*k, *k2) && f(*g, *g2) && f(*h, *h2) && c == c2 && f(*w, *w2),
        (
            Cmd::Text { at: u, text: x, color: c, size: z, center: e },
            Cmd::Text { at: v, text: y, color: c2, size: z2, center: e2 },
        ) => p(u, v) && x == y && c == c2 && f(*z, *z2) && e == e2,
        (Cmd::Shadow { shape: u, sigma: k, color: c }, Cmd::Shadow { shape: v, sigma: k2, color: c2 }) => {
            shape(u, v) && f(*k, *k2) && c == c2
        }
        _ => false,
    }
}

/// The clip `SceneCanvas` puts around a damage rectangle: device pixels in, scene units out.
fn clip_cmd((x0, y0, x1, y1): PixelRect, s: f32) -> Cmd {
    Cmd::ClipRound {
        rect: Rect::new(
            (x0 as f32 - CLIP_SLACK) / s,
            (y0 as f32 - CLIP_SLACK) / s,
            ((x1 - x0) as f32 + 2.0 * CLIP_SLACK) / s,
            ((y1 - y0) as f32 + 2.0 * CLIP_SLACK) / s,
        ),
        radius: 0.0,
    }
}

/// The pixels the SDK's loops visit for a device box: one pixel of slack on each side, inside the frame.
fn draw_range(bb: [f32; 4], w: usize, h: usize) -> (usize, usize, usize, usize) {
    let x0 = ((bb[0].floor() as i64) - 1).max(0) as usize;
    let y0 = ((bb[1].floor() as i64) - 1).max(0) as usize;
    let x1 = (((bb[2].ceil() as i64) + 1).max(0) as usize).min(w);
    let y1 = (((bb[3].ceil() as i64) + 1).max(0) as usize).min(h);
    (x0, x1, y0, y1)
}

/// The half width of a stroke in device pixels, at least half a pixel: the SDK's `hw`.
fn half_width(width: f32, s: f32) -> f32 {
    (width * s).max(1.0) * 0.5
}

fn points_box(pts: &[Point]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in pts {
        b = [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)];
    }
    b
}

fn finite(r: &Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite()
}

fn finite_shape(shape: Shape) -> bool {
    match shape {
        Shape::Ellipse(r) => finite(&r),
        Shape::Round(r, k) => finite(&r) && k.is_finite(),
    }
}

/// The SDK's private `Fill` (raster.rs:32-52), copied exactly; its `diagonal_run` is not mirrored here.
enum Fill {
    Solid(Color),
    Grad { top: Color, bottom: Color, vertical: bool, bx: f32, by: f32, inv_v: f32, inv_d: f32 },
}

impl Fill {
    fn grad(top: Color, bottom: Color, vertical: bool, bx: f32, by: f32, bw: f32, bh: f32) -> Fill {
        if top == bottom {
            return Fill::Solid(top);
        }
        Fill::Grad { top, bottom, vertical, bx, by, inv_v: 1.0 / bh.max(1e-3), inv_d: 1.0 / (bw + bh).max(1e-3) }
    }
    fn at(&self, x: f32, y: f32) -> Color {
        match self {
            Fill::Solid(c) => *c,
            Fill::Grad { top, bottom, vertical, bx, by, inv_v, inv_d } => {
                let t = if *vertical { (y - by) * inv_v } else { ((x - bx) + (y - by)) * inv_d };
                top.mix(*bottom, t)
            }
        }
    }
}

/// A `Shape` in device pixels, with the same arithmetic as the SDK's `Sdf` (raster.rs:249-272, 296-298); the SDK's row passes are not mirrored here.
#[derive(Clone, Copy)]
struct Sdf {
    ellipse: bool,
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
}

impl Sdf {
    fn new(shape: Shape, s: f32) -> Sdf {
        let (rect, ellipse, r) = match shape {
            Shape::Ellipse(r) => (r, true, 0.0),
            Shape::Round(r, k) => (r, false, k),
        };
        Sdf {
            ellipse,
            cx: (rect.x + rect.w * 0.5) * s,
            cy: (rect.y + rect.h * 0.5) * s,
            hx: rect.w * 0.5 * s,
            hy: rect.h * 0.5 * s,
            r: r * s,
        }
    }
    fn dist(&self, px: f32, py: f32) -> f32 {
        if self.ellipse {
            sd_ellipse(px, py, self.cx, self.cy, self.hx, self.hy)
        } else {
            sd_round(px, py, self.cx, self.cy, self.hx, self.hy, self.r)
        }
    }
    fn bb(&self, pad: f32) -> [f32; 4] {
        [self.cx - self.hx - pad, self.cy - self.hy - pad, self.cx + self.hx + pad, self.cy + self.hy + pad]
    }
}

/// SDK raster.rs:76, copied exactly.
fn sd_round(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let r = r.min(hx).min(hy).max(0.0);
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// SDK raster.rs:84, copied exactly.
fn sd_ellipse(px: f32, py: f32, cx: f32, cy: f32, a: f32, b: f32) -> f32 {
    let (a, b) = (a.max(1e-3), b.max(1e-3));
    let (dx, dy) = ((px - cx) / a, (py - cy) / b);
    ((dx * dx + dy * dy).sqrt() - 1.0) * a.min(b)
}

/// The SDK's `seg_dist` arithmetic (raster.rs:90-98); a point segment divides by 1 there, where this returns t = 0 (the same for finite points).
fn seg_dist(px: f32, py: f32, a: Point, b: Point) -> f32 {
    let (vx, vy) = (b.x - a.x, b.y - a.y);
    let (wx, wy) = (px - a.x, py - a.y);
    let l2 = vx * vx + vy * vy;
    let t = if l2 > 0.0 { ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (wx - vx * t, wy - vy * t);
    (dx * dx + dy * dy).sqrt()
}

/// SDK raster.rs:100, copied exactly.
fn poly_dist(pts: &[Point], closed: bool, px: f32, py: f32) -> f32 {
    let n = pts.len();
    let mut d = f32::MAX;
    let last = if closed { n } else { n.saturating_sub(1) };
    for i in 0..last {
        d = d.min(seg_dist(px, py, pts[i], pts[(i + 1) % n]));
    }
    d
}

/// The SDK's `poly_signed` test and distance (raster.rs:110-125), the same arithmetic.
fn poly_signed(pts: &[Point], px: f32, py: f32) -> f32 {
    let n = pts.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (pts[i], pts[j]);
        if (a.y > py) != (b.y > py) && px < (b.x - a.x) * (py - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    let d = poly_dist(pts, true, px, py);
    if inside { -d } else { d }
}

/// The SDK's `erfc` formula (raster.rs:550-560).
fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let p = 1.0 + z * (0.278393 + z * (0.230389 + z * (0.000972 + z * 0.078108)));
    let p2 = p * p;
    let r = 1.0 / (p2 * p2);
    if x >= 0.0 { r } else { 2.0 - r }
}

/// The SDK's `Framebuffer::draw` (raster.rs:1722-1735) over `span` only; no scene clip is active.
fn draw_pixels<D: Fn(f32, f32) -> f32>(pixels: &mut [u32], width: usize, span: [usize; 4], dist: D, fill: &Fill) {
    let [x0, x1, y0, y1] = span;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = &mut pixels[y * width + x0..y * width + x1];
        for (k, p) in row.iter_mut().enumerate() {
            let px = (x0 + k) as f32 + 0.5;
            let cov = (0.5 - dist(px, py)).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            blend_col(p, fill.at(px, py), cov);
        }
    }
}

/// The SDK's `Framebuffer::shade` (raster.rs:896-908) over `span` only, with clip coverage 1.
fn shade_pixels<F: FnMut(&mut u32, f32, f32, f32)>(pixels: &mut [u32], width: usize, span: [usize; 4], mut f: F) {
    let [x0, x1, y0, y1] = span;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            f(&mut pixels[y * width + x], px, py, 1.0);
        }
    }
}

/// Source-over of `col` at `cov`: the SDK's `blend` (raster.rs:1764-1772).
#[inline(always)]
fn blend_col(dst: &mut u32, col: Color, cov: f32) {
    let a = col.alpha_f() * cov;
    if a <= 0.0 {
        return;
    }
    let v = *dst;
    *dst = (channel(col.r() as f32, (v >> 16) & 255, a) << 16)
        | (channel(col.g() as f32, (v >> 8) & 255, a) << 8)
        | channel(col.b() as f32, v & 255, a);
}

/// Multiplies the pixel toward `col`: the SDK's `darken` (raster.rs:2011-2013, 2041-2050).
#[inline(always)]
fn darken(dst: &mut u32, col: Color, cov: f32) {
    let a = col.alpha_f() * cov;
    if a <= 0.0 {
        return;
    }
    let ch = |s: u8, d: u32| round_u8(d as f32 * (1.0 - a * (1.0 - s as f32 / 255.0)));
    let v = *dst;
    *dst = (ch(col.r(), (v >> 16) & 255) << 16) | (ch(col.g(), (v >> 8) & 255) << 8) | ch(col.b(), v & 255);
}

/// `v.round() as u32` for a non-negative value in 0..=255: the same bits, without a libcall on x86_64.
#[inline(always)]
fn round_u8(v: f32) -> u32 {
    let t = v as u32;
    t + u32::from(v - t as f32 >= 0.5)
}

fn rgb(c: Color) -> [f32; 3] {
    [c.r() as f32, c.g() as f32, c.b() as f32]
}

/// Source-over of `col` at `a` (alpha times coverage) onto one opaque pixel: the SDK's `blend`.
#[inline(always)]
fn blend(dst: &mut u32, col: [f32; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    blend_px(dst, col, a);
}

/// One pixel of [`blend_const`], for a one-pixel-wide run.
#[inline(always)]
fn blend_px(dst: &mut u32, col: [f32; 3], a: f32) {
    let v = *dst;
    *dst = (channel(col[0], (v >> 16) & 255, a) << 16)
        | (channel(col[1], (v >> 8) & 255, a) << 8)
        | channel(col[2], v & 255, a);
}

/// Source-over of one colour at one constant alpha over a run of pixels: the same operations as
/// [`blend`], with no branches, so it vectorises.
#[inline(always)]
fn blend_const(row: &mut [u32], col: [f32; 3], a: f32) {
    for p in row {
        blend_px(p, col, a);
    }
}

/// `f32::round` of a value in 0..=255, by truncation and a half test: the same result, and cheaper on x86_64.
#[inline(always)]
fn channel(s: f32, d: u32, a: f32) -> u32 {
    let d = d as f32;
    let v = d + (s - d) * a;
    let t = v as u32;
    t + u32::from(v - t as f32 >= 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::dri::goodlookindri::color::Color as C;
    use goodlookindri_shell::text;
    use openplugin::dri::SceneCanvas;

    /// The scales the pictures are checked at: the usual ones, and the fractional ones Windows and Linux reach.
    const PICTURE_SCALES: [f32; 10] = [1.0, 1.1, 1.333, 1.5, 1.75, 2.0, 2.0416667, 2.2916667, 2.35, 2.7];

    /// The static layer: a gradient ground, a box and a legend.
    fn layer() -> Scene {
        let mut s = Scene::new();
        let (w, h) = (super::super::WIDTH as f32, super::super::HEIGHT as f32);
        s.fill_rect(Rect::new(0.0, 0.0, w, h), C(0xff1c_2a36), C(0xff0c_1218), true);
        s.fill_round(Rect::new(12.0, 12.0, 200.0, 60.0), 10.0, C(0xff33_4a5c), C(0xff33_4a5c), false);
        s.text(Point::new(24.0, 40.0), "LAYER", C(0xffd0_d8e0), 14.0, false);
        s
    }

    /// The moving parts of one step: curves, boxes, a gradient, a closed outline, a clipped curve, a line,
    /// and see-through one-pixel columns for `scale`.
    fn live(step: u32, scale: f32) -> Scene {
        let t = step as f32 * 2.5;
        let curve: Vec<Point> = (0..60)
            .map(|i| {
                let x = i as f32 * 6.5 + 0.3;
                Point::new(x + t, 60.0 + 30.0 * ((x + t) * 0.05).sin())
            })
            .collect();
        let mut s = Scene::new();
        s.stroke_poly(curve.clone(), C(0x80ff_c040), 1.7, false);
        s.stroke_poly(curve, C(0xffff_ffff), 0.5, false);
        s.fill_rect(Rect::new(20.0 + t, 120.0, 60.0, 14.0), C(0xff30_a0ff), C(0xff30_a0ff), false);
        s.fill_rect(Rect::new(100.0, 120.0, 60.0, 14.0), C(0xc0ff_0000), C(0xc0ff_0000), false);
        s.fill_rect(Rect::new(180.0, 120.0, 60.0, 14.0), C(0xff00_0000), C(0xff80_8080), true);
        s.fill_round(Rect::new(20.0, 150.0, 50.0, 30.0), 9.0, C(0xffe0_e0e0), C(0xffe0_e0e0), false);
        s.fill_round(Rect::new(90.0, 150.0, 50.0, 30.0), 40.0, C(0x90e0_e0e0), C(0x90e0_e0e0), false);
        let tri = vec![Point::new(160.0, 150.0), Point::new(200.0, 150.0), Point::new(180.0, 185.0)];
        s.stroke_poly(tri, C(0xff00_ff00), 2.0, true);
        s.clip_round(Rect::new(220.0, 140.0, 80.0, 40.0), 6.0);
        s.stroke_poly(vec![Point::new(214.0, 175.0), Point::new(310.0, 135.0)], C(0xffff_00ff), 3.0, false);
        s.pop_clip();
        s.line(Point::new(330.0, 150.0), Point::new(380.0, 190.0), C(0xff00_ffff), 1.0);
        // One-device-pixel columns, like kit::columns' ragged ends, in a see-through colour. Built for
        // `scale` directly so the test does not race other tests on the global device scale.
        let k = scale.max(1.0);
        for col in 20..215 {
            let x = (col as f32 + 0.5) / k;
            let y = 270.0 + 18.0 * ((x + t) * 0.07).sin();
            let (top, bottom) = (y.min(300.0), y.max(300.0));
            if bottom - top > 1e-3 {
                let r = Rect::new(col as f32 / k, top, 1.0 / k, bottom - top);
                s.fill_rect(r, C(0x802e_8bff), C(0x802e_8bff), true);
            }
        }
        // Runs of one colour: edges just inside and outside the pixel grid, almost and wholly see-through colours,
        // a gradient that starts in the run's colour, and a font change that the text after the run needs.
        let run = |s: &mut Scene, y: f32, c: C| {
            for i in 0..20 {
                let f = i as f32;
                s.fill_rect(Rect::new(400.0 + 12.05 * f, y, 6.0 + 0.07 * f, 8.0), c, c, true);
            }
        };
        for (k, c) in [0xffff_ffff, 0x01ff_ffff, 0x02ff_ffff, 0x00ff_ffff].into_iter().enumerate() {
            run(&mut s, 120.0 + 10.0 * k as f32, C(c));
        }
        let white = C(0xffff_ffff);
        s.fill_rect(Rect::new(400.0, 170.0, 20.0, 8.0), white, white, true);
        s.fill_rect(Rect::new(430.0, 170.0, 20.0, 8.0), white, C(0xff00_0000), true);
        s.fill_rect(Rect::new(460.0, 170.0, 20.0, 8.0), white, white, true);
        s.font(text::register(text::bundled::JETBRAINS_MONO_REGULAR).unwrap());
        s.fill_rect(Rect::new(490.0, 170.0, 20.0, 8.0), white, white, true);
        s.text(Point::new(400.0, 200.0), "FONT", white, 14.0, false);
        s.font(FontId::DEFAULT);
        s.text(Point::new(40.0, 230.0), format!("STEP {step}"), C(0xffff_ffff), 14.0, false);
        s
    }

    fn rf(seed: &mut u64) -> f32 {
        (next(seed) >> 40) as f32 / 16_777_216.0
    }

    fn rc(seed: &mut u64) -> C {
        let v = next(seed);
        C(((((v >> 56) & 255) as u32) << 24) | (v as u32 & 0x00ff_ffff))
    }

    fn kind_name(c: &Cmd) -> &'static str {
        match c {
            Cmd::FillEllipse { .. } => "FillEllipse",
            Cmd::StrokeEllipse { .. } => "StrokeEllipse",
            Cmd::FillRoundRect { .. } => "FillRoundRect",
            Cmd::StrokeRoundRect { .. } => "StrokeRoundRect",
            Cmd::FillRect { .. } => "FillRect",
            Cmd::Line { .. } => "Line",
            Cmd::FillPoly { .. } => "FillPoly",
            Cmd::StrokePoly { closed: false, .. } => "StrokePolyOpen",
            Cmd::StrokePoly { closed: true, .. } => "StrokePolyClosed",
            Cmd::StrokeArc { .. } => "StrokeArc",
            Cmd::Text { .. } => "Text",
            Cmd::ClipRound { .. } => "ClipRound",
            Cmd::PopClip => "PopClip",
            Cmd::Fill { .. } => "Fill",
            Cmd::Shadow { .. } => "Shadow",
            Cmd::InnerShadow { .. } => "InnerShadow",
            Cmd::Image { .. } => "Image",
            Cmd::Font(_) => "Font",
            _ => "Other",
        }
    }

    /// One random command of any kind, including gradients, closed outlines, arcs, shadows, clips and images.
    fn random_any(seed: &mut u64, max_x: f32, max_y: f32, kind: u32) -> Cmd {
        use openplugin::dri::goodlookindri::scene::{Blend, Image, Paint, Stops};
        use std::sync::Arc;
        let rect = |seed: &mut u64| {
            Rect::new(rf(seed) * max_x, rf(seed) * max_y, (rf(seed) - 0.3) * max_x * 0.5, (rf(seed) - 0.3) * max_y * 0.5)
        };
        let pt = |seed: &mut u64| Point::new(rf(seed) * max_x, rf(seed) * max_y);
        let col = |seed: &mut u64| rc(seed);
        match kind % 18 {
            0 => {
                let top = col(seed);
                let bottom = if next(seed) & 1 == 0 { top } else { col(seed) };
                Cmd::FillRect { rect: rect(seed), top, bottom, vertical: next(seed) & 1 == 0 }
            }
            1 => {
                let top = col(seed);
                let bottom = if next(seed) & 1 == 0 { top } else { col(seed) };
                let radius = [0.0, rf(seed) * 12.0, 1.0e6, -3.0][(next(seed) % 4) as usize];
                Cmd::FillRoundRect { rect: rect(seed), radius, top, bottom, vertical: next(seed) & 1 == 0 }
            }
            2 => Cmd::StrokeRoundRect {
                rect: rect(seed),
                radius: [0.0, rf(seed) * 12.0, 1.0e6, -3.0][(next(seed) % 4) as usize],
                color: col(seed),
                width: [0.0, 1.0, rf(seed) * 4.0][(next(seed) % 3) as usize],
            },
            3 => {
                let top = col(seed);
                let bottom = if next(seed) & 1 == 0 { top } else { col(seed) };
                Cmd::FillEllipse { rect: rect(seed), top, bottom, diagonal: next(seed) & 1 == 0 }
            }
            4 => Cmd::StrokeEllipse { rect: rect(seed), color: col(seed), width: [0.0, 1.0, rf(seed) * 4.0][(next(seed) % 3) as usize] },
            5 => Cmd::Line { a: pt(seed), b: pt(seed), color: col(seed), width: [0.0, 1.0, rf(seed) * 4.0][(next(seed) % 3) as usize] },
            6 => {
                let n = 3 + (next(seed) % 4) as usize;
                let pts: Vec<Point> = (0..n).map(|_| pt(seed)).collect();
                Cmd::FillPoly { pts, top: col(seed), bottom: col(seed), diagonal: next(seed) & 1 == 0 }
            }
            7 => {
                let n = 2 + (next(seed) % 4) as usize;
                let pts: Vec<Point> = (0..n).map(|_| pt(seed)).collect();
                Cmd::StrokePoly { pts, color: col(seed), width: rf(seed) * 4.0, closed: false }
            }
            8 => {
                let n = 2 + (next(seed) % 4) as usize;
                let pts: Vec<Point> = (0..n).map(|_| pt(seed)).collect();
                Cmd::StrokePoly { pts, color: col(seed), width: rf(seed) * 4.0, closed: true }
            }
            9 => Cmd::StrokeArc {
                center: pt(seed),
                radius: rf(seed) * max_x.min(max_y) * 0.3,
                from: (rf(seed) - 0.5) * 8.0,
                to: (rf(seed) - 0.5) * 8.0,
                color: col(seed),
                width: [0.0, 1.0, rf(seed) * 4.0][(next(seed) % 3) as usize],
            },
            10 => {
                let r = rect(seed);
                let shape = if next(seed) & 1 == 0 { Shape::Ellipse(r) } else { Shape::Round(r, rf(seed) * 12.0) };
                Cmd::Shadow { shape, sigma: 0.1 + rf(seed) * 5.0, color: col(seed) }
            }
            11 => Cmd::Text {
                at: pt(seed),
                text: format!("T{}", next(seed) % 100),
                color: col(seed),
                size: 8.0 + (next(seed) % 8) as f32,
                center: next(seed) & 1 == 0,
            },
            12 => {
                let r = rect(seed);
                let shape = if next(seed) & 1 == 0 { Shape::Ellipse(r) } else { Shape::Round(r, rf(seed) * 12.0) };
                let stops = Stops::two(col(seed), col(seed));
                let paint = match next(seed) % 4 {
                    0 => Paint::Solid(col(seed)),
                    1 => Paint::Linear { stops, angle: rf(seed) * 3.0 },
                    2 => Paint::Radial { stops, center: pt(seed), rx: 1.0 + rf(seed) * max_x * 0.3, ry: 1.0 + rf(seed) * max_y * 0.3, focus: pt(seed) },
                    _ => Paint::Conic { stops, center: pt(seed), start: rf(seed) * 3.0 },
                };
                let blend = match next(seed) % 3 {
                    0 => Blend::Over,
                    1 => Blend::Add,
                    _ => Blend::Screen,
                };
                Cmd::Fill { shape, paint, feather: if next(seed) & 1 == 0 { 0.0 } else { rf(seed) * 8.0 }, blend }
            }
            13 => {
                let r = rect(seed);
                let shape = if next(seed) & 1 == 0 { Shape::Ellipse(r) } else { Shape::Round(r, rf(seed) * 12.0) };
                Cmd::InnerShadow { shape, offset: pt(seed), sigma: 0.1 + rf(seed) * 5.0, color: col(seed) }
            }
            14 => {
                let img = Arc::new(Image::new(2, 2, vec![0xff33_66cc, 0x8040_80c0, 0x00ff_ffff, 0xffff_ffff]));
                Cmd::Image { img, dest: rect(seed), opacity: rf(seed) }
            }
            15 => Cmd::ClipRound { rect: rect(seed), radius: rf(seed) * 12.0 },
            16 => Cmd::PopClip,
            _ => Cmd::Font(FontId::DEFAULT),
        }
    }

    fn mutate_invalid(cmd: &mut Cmd, variant: usize) -> bool {
        match (variant % 22, cmd) {
            (0, Cmd::FillRect { rect, .. }) => rect.x = f32::NAN,
            (1, Cmd::FillRoundRect { rect, .. }) => rect.y = f32::INFINITY,
            (2, Cmd::FillEllipse { rect, .. }) => rect.w = f32::NEG_INFINITY,
            (3, Cmd::StrokeEllipse { rect, .. }) => rect.h = 0.0,
            (4, Cmd::Line { a, .. }) => a.x = f32::NAN,
            (5, Cmd::StrokePoly { pts, closed: false, .. }) => {
                if let Some(p) = pts.first_mut() {
                    p.y = f32::INFINITY;
                } else {
                    return false;
                }
            }
            (6, Cmd::FillPoly { pts, .. }) => {
                if let Some(p) = pts.first_mut() {
                    p.x = f32::NEG_INFINITY;
                } else {
                    return false;
                }
            }
            (7, Cmd::StrokeArc { center, .. }) => center.x = f32::NAN,
            (8, Cmd::StrokeArc { center, .. }) => center.y = 0.0,
            (9, Cmd::FillRoundRect { radius, .. }) => *radius = f32::NAN,
            (10, Cmd::StrokeRoundRect { radius, .. }) => *radius = f32::INFINITY,
            (11, Cmd::StrokeRoundRect { radius, .. }) => *radius = f32::NEG_INFINITY,
            (12, Cmd::FillRoundRect { radius, .. }) => *radius = 0.0,
            (13, Cmd::StrokeRoundRect { radius, .. }) => *radius = -5.0,
            (14, Cmd::StrokeRoundRect { width, .. }) => *width = f32::NAN,
            (15, Cmd::StrokeEllipse { width, .. }) => *width = f32::INFINITY,
            (16, Cmd::Line { width, .. }) => *width = f32::NEG_INFINITY,
            (17, Cmd::StrokePoly { width, closed: true, .. }) => *width = 0.0,
            (18, Cmd::StrokeArc { width, .. }) => *width = -3.0,
            (19, Cmd::FillRect { rect, .. }) => rect.x = -10.0,
            (20, Cmd::FillRect { rect, .. }) => rect.y = 0.0,
            (21, Cmd::StrokeRoundRect { rect, .. }) => rect.w = -20.0,
            _ => return false,
        }
        true
    }

    fn inject_invalid(cmds: &mut [Cmd], unclipped: &[usize], variant: usize) {
        for &i in unclipped {
            if mutate_invalid(&mut cmds[i], variant) {
                return;
            }
        }
        for c in cmds.iter_mut() {
            if mutate_invalid(c, variant) {
                return;
            }
        }
    }

    /// A point on the painted shape, for aiming regions at thin or curved commands.
    fn aim_point(c: &Cmd, s: f32) -> Option<(f32, f32)> {
        let box_edge = |r: &Rect| {
            let (x, y, w, h) = (r.x * s, r.y * s, r.w * s, r.h * s);
            let (x0, x1) = (x.min(x + w), x.max(x + w));
            let y0 = y.min(y + h);
            Some(((x0 + x1) * 0.5, y0))
        };
        let seg_mid = |pts: &[Point]| {
            let (a, b) = (pts.first()?.mul(s), pts.get(1)?.mul(s));
            Some(((a.x + b.x) * 0.5, (a.y + b.y) * 0.5))
        };
        match c {
            Cmd::FillRect { rect, .. }
            | Cmd::FillRoundRect { rect, .. }
            | Cmd::FillEllipse { rect, .. }
            | Cmd::StrokeRoundRect { rect, .. }
            | Cmd::StrokeEllipse { rect, .. } => box_edge(rect),
            Cmd::Line { a, b, .. } => {
                let (a, b) = (a.mul(s), b.mul(s));
                Some(((a.x + b.x) * 0.5, (a.y + b.y) * 0.5))
            }
            Cmd::FillPoly { pts, .. } | Cmd::StrokePoly { pts, .. } => seg_mid(pts),
            Cmd::StrokeArc { center, radius, from, to, .. } => {
                let mid = (*from + *to) * 0.5;
                let r = *radius * s;
                let c = center.mul(s);
                Some((c.x + r * mid.cos(), c.y + r * mid.sin()))
            }
            Cmd::Shadow { shape, .. } => {
                let r = shape.rect();
                Some(((r.x + r.w * 0.5) * s, (r.y + r.h * 0.5) * s))
            }
            Cmd::Text { at, .. } => Some((at.x * s, at.y * s)),
            Cmd::Fill { shape, .. } | Cmd::InnerShadow { shape, .. } => {
                let r = shape.rect();
                Some(((r.x + r.w * 0.5) * s, (r.y + r.h * 0.5) * s))
            }
            Cmd::Image { dest, .. } => Some(((dest.x + dest.w * 0.5) * s, (dest.y + dest.h * 0.5) * s)),
            Cmd::ClipRound { rect, .. } => box_edge(rect),
            _ => None,
        }
    }

    fn box_target(seed: &mut u64, bb: [f32; 4], w: usize, h: usize) -> (f32, f32) {
        let (x0, x1) = (bb[0].min(bb[2]).clamp(0.0, w as f32), bb[0].max(bb[2]).clamp(0.0, w as f32));
        let (y0, y1) = (bb[1].min(bb[3]).clamp(0.0, h as f32), bb[1].max(bb[3]).clamp(0.0, h as f32));
        let t = rf(seed);
        if next(seed) & 1 == 0 {
            match next(seed) % 4 {
                0 => (x0, y0),
                1 => (x1, y0),
                2 => (x0, y1),
                _ => (x1, y1),
            }
        } else {
            match next(seed) % 4 {
                0 => (x0 + (x1 - x0) * t, y0),
                1 => (x1, y0 + (y1 - y0) * t),
                2 => (x0 + (x1 - x0) * t, y1),
                _ => (x0, y0 + (y1 - y0) * t),
            }
        }
    }

    /// Bounding box for counting solo replay changes (the SDK's commands that `cmd_box` leaves unbounded).
    fn solo_box(c: &Cmd, s: f32, w: usize, h: usize) -> PixelRect {
        match c {
            Cmd::ClipRound { .. } | Cmd::PopClip | Cmd::Font(_) => (0, 0, 0, 0),
            Cmd::Image { dest, .. } => {
                let (x, y, ww, hh) = (dest.x * s, dest.y * s, dest.w * s, dest.h * s);
                let (x0, x1) = (x.min(x + ww) - 2.0, x.max(x + ww) + 2.0);
                let (y0, y1) = (y.min(y + hh) - 2.0, y.max(y + hh) + 2.0);
                box_pixels([x0, y0, x1, y1], w, h).unwrap_or((0, 0, 0, 0))
            }
            Cmd::Fill { shape, .. } | Cmd::InnerShadow { shape, .. } => {
                let r = shape.rect();
                let (x, y, ww, hh) = (r.x * s, r.y * s, r.w * s, r.h * s);
                let (x0, x1) = (x.min(x + ww) - 2.0, x.max(x + ww) + 2.0);
                let (y0, y1) = (y.min(y + hh) - 2.0, y.max(y + hh) + 2.0);
                box_pixels([x0, y0, x1, y1], w, h).unwrap_or((0, 0, 0, 0))
            }
            _ => cmd_box(c, s).map_or((0, 0, w, h), |b| box_pixels(b, w, h).unwrap_or((0, 0, 0, 0))),
        }
    }

    /// Random commands of every kind, random regions aimed at the commands, invalid values in some scenes,
    /// at every picture scale: native painters equal `Framebuffer::replay` inside each region and leave the
    /// rest untouched (the 1 px damage-clip ring is restored as `paint_rects` does). Prints, per kind, how many
    /// regions the command changed when replayed alone on the starting pixels.
    #[test]
    fn native_painters_equal_replay_in_region() {
        use std::collections::BTreeMap;
        let scales = [1.0f32, 1.1, 1.333, 1.5, 1.75, 2.0, 2.0416667, 2.2916667, 2.35, 2.7, 3.0, 4.0];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut hits: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut invalid_variant = 0usize;
        let mut scene_index = 0usize;
        for scale in scales {
            let (s, w, h) = frame_size(scale);
            // Bounded device-space geometry keeps 40 regions x every command fast at large scales.
            let (max_x, max_y) = (360.0 / s, 240.0 / s);
            let cases = if scale >= 3.0 { 2 } else { 3 };
            for case in 0..cases {
                let mut base: Vec<Cmd> = Vec::new();
                let kinds = [0u32, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 17];
                for &kind in &kinds {
                    base.push(random_any(&mut seed, max_x, max_y, kind));
                }
                let extra = (next(&mut seed) % 5) as usize;
                for _ in 0..extra {
                    let kind = kinds[(next(&mut seed) % kinds.len() as u64) as usize];
                    base.push(random_any(&mut seed, max_x, max_y, kind));
                }
                for i in (1..base.len()).rev() {
                    let j = (next(&mut seed) % (i as u64 + 1)) as usize;
                    base.swap(i, j);
                }
                let len = base.len();
                let clip_start = (next(&mut seed) % (len as u64 / 2 + 1)) as usize;
                let clip_len = 1 + (next(&mut seed) % (len as u64 / 3).max(1)) as usize;
                let clip_end = (clip_start + clip_len).min(len);
                let mut scene = Scene::new();
                scene.cmds.extend(base[..clip_start].iter().cloned());
                let clip_at = scene.cmds.len();
                scene.cmds.push(random_any(&mut seed, max_x, max_y, 15));
                scene.cmds.extend(base[clip_start..clip_end].iter().cloned());
                scene.cmds.push(Cmd::PopClip);
                let after_pop = scene.cmds.len();
                scene.cmds.extend(base[clip_end..].iter().cloned());
                let mut unclipped: Vec<usize> = (0..clip_at).collect();
                unclipped.extend(after_pop..scene.cmds.len());
                let variant = invalid_variant;
                let has_invalid = !scene_index.is_multiple_of(3);
                scene_index += 1;
                if has_invalid {
                    inject_invalid(&mut scene.cmds, &unclipped, variant);
                    invalid_variant += 1;
                }
                let nonfinite = has_invalid
                    && matches!(variant % 22, 0 | 1 | 2 | 4 | 5 | 6 | 7 | 9 | 10 | 11 | 14 | 15 | 16);

                let start: Vec<u32> = (0..w * h).map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 8) & 0x00ff_ffff).collect();
                let mut expected = Framebuffer::new(w, h);
                expected.pixels.copy_from_slice(&start);
                expected.replay(&scene, s);

                let mut regions: Vec<([usize; 4], bool)> = Vec::new();
                let offset = (next(&mut seed) % scene.cmds.len() as u64) as usize;
                for r in 0..36usize {
                    let ci = (r + offset) % scene.cmds.len();
                    let c = &scene.cmds[ci];
                    let bb = cmd_box(c, s).unwrap_or([0.0, 0.0, w as f32, h as f32]);
                    let mut target = if r % 2 == 0 {
                        aim_point(c, s).unwrap_or((rf(&mut seed) * w as f32, rf(&mut seed) * h as f32))
                    } else {
                        box_target(&mut seed, bb, w, h)
                    };
                    if !target.0.is_finite() || !target.1.is_finite() {
                        target = (rf(&mut seed) * w as f32, rf(&mut seed) * h as f32);
                    }
                    let rw = (1 + (next(&mut seed) % 80) as usize).min(w);
                    let rh = (1 + (next(&mut seed) % 80) as usize).min(h);
                    let ox = (next(&mut seed) % rw as u64) as i64;
                    let oy = (next(&mut seed) % rh as u64) as i64;
                    let x0 = (target.0.floor() as i64 - ox).clamp(0, (w - rw) as i64) as usize;
                    let y0 = (target.1.floor() as i64 - oy).clamp(0, (h - rh) as i64) as usize;
                    regions.push(([x0, x0 + rw, y0, y0 + rh], true));
                }
                for k in 0..3 {
                    let rw = (1 + (next(&mut seed) % 80) as usize).min(w);
                    let rh = (1 + (next(&mut seed) % 80) as usize).min(h);
                    let (x0, y0) = match k {
                        0 => (0, (next(&mut seed) % (h - rh + 1) as u64) as usize),
                        1 => (w - rw, (next(&mut seed) % (h - rh + 1) as u64) as usize),
                        _ => ((next(&mut seed) % (w - rw + 1) as u64) as usize, h - rh),
                    };
                    regions.push(([x0, x0 + rw, y0, y0 + rh], true));
                }
                regions.push(([0, w, 0, h], false));

                // Count, per kind, the regions where replaying the command alone on `start` changes a pixel.
                let mut solo = Framebuffer::new(w, h);
                for cmd in &scene.cmds {
                    if matches!(cmd, Cmd::ClipRound { .. } | Cmd::PopClip | Cmd::Font(_)) {
                        continue;
                    }
                    solo.pixels.copy_from_slice(&start);
                    let mut one = Scene::new();
                    one.cmds.push(cmd.clone());
                    solo.replay(&one, s);
                    let (bx0, by0, bx1, by1) = solo_box(cmd, s, w, h);
                    if bx0 >= bx1 || by0 >= by1 {
                        continue;
                    }
                    let kind = kind_name(cmd);
                    for &(region, _) in &regions {
                        let [rx0, rx1, ry0, ry1] = region;
                        let (sx0, sx1) = (rx0.max(bx0), rx1.min(bx1));
                        let (sy0, sy1) = (ry0.max(by0), ry1.min(by1));
                        if sx0 >= sx1 || sy0 >= sy1 {
                            continue;
                        }
                        let mut changed = false;
                        'scan: for y in sy0..sy1 {
                            let row = y * w;
                            for x in sx0..sx1 {
                                if solo.pixels[row + x] != start[row + x] {
                                    changed = true;
                                    break 'scan;
                                }
                            }
                        }
                        if changed {
                            *hits.entry(kind).or_insert(0) += 1;
                        }
                    }
                }

                let mut fast = Fast::new();
                fast.fb = Framebuffer::new(w, h);
                fast.xs = (0..w).map(|x| x as f32 + 0.5).collect();
                fast.dd = vec![f32::MAX; w];
                for (ri, &(region, use_clip)) in regions.iter().enumerate() {
                    fast.fb.pixels.copy_from_slice(&start);
                    let [x0, x1, y0, y1] = region;
                    let clip = use_clip.then(|| clip_cmd((x0, y0, x1, y1), s));
                    let mut ring = Vec::new();
                    if use_clip {
                        for y in y0.saturating_sub(1)..(y1 + 1).min(h) {
                            for x in x0.saturating_sub(1)..(x1 + 1).min(w) {
                                if x < x0 || x >= x1 || y < y0 || y >= y1 {
                                    ring.push((y * w + x, start[y * w + x]));
                                }
                            }
                        }
                    }
                    fast.run(&scene.cmds, s, region, clip.as_ref());
                    for (i, v) in ring {
                        fast.fb.pixels[i] = v;
                    }
                    for y in y0..y1 {
                        let row = y * w;
                        for x in x0..x1 {
                            assert_eq!(
                                fast.fb.pixels[row + x],
                                expected.pixels[row + x],
                                "scale {scale} case {case} region {ri} {region:?} pixel ({x},{y})"
                            );
                        }
                    }
                    // A non-finite SDK command can paint outside the damage clip (NaN * 0 stays NaN);
                    // its whole-frame region above already proves candidate == expected on every pixel.
                    if !nonfinite {
                        for y in 0..h {
                            let row = y * w;
                            if y < y0 || y >= y1 {
                                assert!(
                                    fast.fb.pixels[row..row + w] == start[row..row + w],
                                    "scale {scale} case {case} region {ri} {region:?}: row {y} changed outside"
                                );
                            } else {
                                assert!(
                                    fast.fb.pixels[row..row + x0] == start[row..row + x0],
                                    "scale {scale} case {case} region {ri} {region:?}: row {y} changed left"
                                );
                                assert!(
                                    fast.fb.pixels[row + x1..row + w] == start[row + x1..row + w],
                                    "scale {scale} case {case} region {ri} {region:?}: row {y} changed right"
                                );
                            }
                        }
                    }
                }
            }
        }
        for k in [
            "FillEllipse",
            "StrokeEllipse",
            "FillRoundRect",
            "StrokeRoundRect",
            "FillRect",
            "Line",
            "FillPoly",
            "StrokePolyOpen",
            "StrokePolyClosed",
            "StrokeArc",
            "Shadow",
        ] {
            let n = *hits.get(k).unwrap_or(&0);
            assert!(n > 0, "native kind {k} changed no region in the test");
        }
        println!("region hits per kind: {hits:?}");
    }

    /// Layer rectangles join at the gap, not one pixel beyond, in chains; finish keeps the layer and
    /// damage caps and share limits.
    #[test]
    fn join_near_and_finish_limits() {
        let a = (0usize, 0usize, 10, 10);
        let b = (14usize, 0usize, 24, 10);
        let c = (28usize, 0usize, 38, 10);
        let mut reached = vec![a, b];
        join_near(&mut reached, 4);
        assert_eq!(reached, vec![(0, 0, 24, 10)]);
        let mut missed = vec![a, (15, 0, 25, 10)];
        join_near(&mut missed, 4);
        assert_eq!(missed.len(), 2);
        let mut chain = vec![a, b, c];
        join_near(&mut chain, 4);
        assert_eq!(chain, vec![(0, 0, 38, 10)]);
        let three = vec![(0, 0, 2, 2), (4, 0, 6, 2), (8, 0, 10, 2)];
        assert!(finish(three, 10, 10, 2, 1.0).is_none());
        let two = vec![(4, 0, 6, 2), (0, 0, 2, 2)];
        assert_eq!(finish(two, 10, 10, 2, 1.0), Some(vec![(0, 0, 2, 2), (4, 0, 6, 2)]));
        assert!(finish(vec![(0, 0, 6, 10)], 10, 10, 32, 0.5).is_none());
        assert_eq!(finish(vec![(0, 0, 5, 10)], 10, 10, 32, 0.5), Some(vec![(0, 0, 5, 10)]));
    }

    /// A batched command, then each native kind over it, must equal `Framebuffer::replay`; a lone PopClip must
    /// not pop the damage clip; a shadow keeps the SDK's least sigma.
    #[test]
    fn native_painters_flush_batches_and_guard_edges() {
        use openplugin::dri::goodlookindri::scene::{Blend, Paint};
        let (w, h) = (160usize, 120usize);
        let start: Vec<u32> = (0..w * h).map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 8) & 0x00ff_ffff).collect();
        let a = C(0xffaa_3311);
        let b = C(0xff22_66cc);
        let batch = Cmd::Fill {
            shape: Shape::Round(Rect::new(8.0, 8.0, 50.0, 36.0), 0.0),
            paint: Paint::Solid(a),
            feather: 0.0,
            blend: Blend::Over,
        };
        let rect = Rect::new(24.0, 18.0, 24.0, 16.0);
        let ell = Rect::new(22.0, 14.0, 28.0, 24.0);
        let tri = vec![Point::new(20.0, 20.0), Point::new(52.0, 24.0), Point::new(36.0, 38.0)];
        let natives = [
            ("open stroke", Cmd::StrokePoly { pts: vec![Point::new(18.0, 20.0), Point::new(54.0, 32.0)], color: b, width: 3.0, closed: false }),
            ("fill rect solid", Cmd::FillRect { rect, top: b, bottom: b, vertical: false }),
            ("fill round solid", Cmd::FillRoundRect { rect, radius: 5.0, top: b, bottom: b, vertical: false }),
            ("stroke round", Cmd::StrokeRoundRect { rect: Rect::new(22.0, 16.0, 28.0, 20.0), radius: 5.0, color: b, width: 2.0 }),
            ("fill ellipse", Cmd::FillEllipse { rect: ell, top: b, bottom: b, diagonal: false }),
            ("fill ellipse grad", Cmd::FillEllipse { rect: ell, top: b, bottom: C(0x80ff_ff00), diagonal: true }),
            ("stroke ellipse", Cmd::StrokeEllipse { rect: ell, color: b, width: 2.0 }),
            ("fill rect grad", Cmd::FillRect { rect, top: b, bottom: C(0xff00_ff80), vertical: true }),
            ("line", Cmd::Line { a: Point::new(18.0, 26.0), b: Point::new(54.0, 26.0), color: b, width: 4.0 }),
            ("fill poly", Cmd::FillPoly { pts: tri.clone(), top: b, bottom: b, diagonal: false }),
            ("closed stroke", Cmd::StrokePoly { pts: tri.clone(), color: b, width: 3.0, closed: true }),
            ("stroke arc", Cmd::StrokeArc { center: Point::new(36.0, 26.0), radius: 12.0, from: 0.0, to: 4.0, color: b, width: 3.0 }),
            ("shadow 0.05", Cmd::Shadow { shape: Shape::Ellipse(ell), sigma: 0.05, color: C(0x8000_0000) }),
            ("shadow 0", Cmd::Shadow { shape: Shape::Round(rect, 4.0), sigma: 0.0, color: C(0x80ff_0000) }),
        ];
        for scale in [1.0f32, 2.0] {
            for (name, native) in &natives {
                let mut scene = Scene::new();
                scene.cmds.push(batch.clone());
                scene.cmds.push(native.clone());
                let mut want = Framebuffer::new(w, h);
                want.pixels.copy_from_slice(&start);
                want.replay(&scene, scale);
                let mut fast = Fast::new();
                fast.fb = Framebuffer::new(w, h);
                fast.xs = (0..w).map(|x| x as f32 + 0.5).collect();
                fast.dd = vec![f32::MAX; w];
                fast.fb.pixels.copy_from_slice(&start);
                fast.run(&scene.cmds, scale, [0, w, 0, h], None);
                assert!(fast.fb.pixels == want.pixels, "{name} at scale {scale}: differs after a batched command");
            }
        }
        let mut scene = Scene::new();
        scene.cmds.push(Cmd::PopClip);
        scene.cmds.push(Cmd::Fill {
            shape: Shape::Round(Rect::new(0.0, 0.0, 80.0, 60.0), 0.0),
            paint: Paint::Solid(a),
            feather: 0.0,
            blend: Blend::Over,
        });
        let [x0, x1, y0, y1] = [20usize, 100, 15, 75];
        let mut want = Framebuffer::new(w, h);
        want.pixels.copy_from_slice(&start);
        want.replay(&scene, 1.0);
        let mut fast = Fast::new();
        fast.fb = Framebuffer::new(w, h);
        fast.xs = (0..w).map(|x| x as f32 + 0.5).collect();
        fast.dd = vec![f32::MAX; w];
        fast.fb.pixels.copy_from_slice(&start);
        let mut ring = Vec::new();
        for y in y0.saturating_sub(1)..(y1 + 1).min(h) {
            for x in x0.saturating_sub(1)..(x1 + 1).min(w) {
                if x < x0 || x >= x1 || y < y0 || y >= y1 {
                    ring.push((y * w + x, start[y * w + x]));
                }
            }
        }
        fast.run(&scene.cmds, 1.0, [x0, x1, y0, y1], Some(&clip_cmd((x0, y0, x1, y1), 1.0)));
        for (i, v) in ring {
            fast.fb.pixels[i] = v;
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    assert_eq!(fast.fb.pixels[i], want.pixels[i], "lone PopClip inside ({x},{y})");
                } else {
                    assert_eq!(fast.fb.pixels[i], start[i], "lone PopClip changed outside ({x},{y})");
                }
            }
        }
    }

    /// The layer's clear colour is the background `SceneCanvas` clears to: an empty frame is all of it.
    #[test]
    fn layer_clear_is_the_canvas_background() {
        let mut canvas = SceneCanvas::new(super::super::WIDTH as f32, super::super::HEIGHT as f32);
        assert!(canvas.frame(1.0, |_| {}).pixels.iter().all(|&p| p == LAYER_CLEAR));
    }

    /// Pseudo-random numbers (xorshift).
    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// One random part of a layer: four commands of the kinds the editor's layer draws, at random places.
    fn random_part(seed: &mut u64) -> Vec<Cmd> {
        let mut r = || (next(seed) >> 40) as f32 / 16_777_216.0;
        let (w, h) = (super::super::WIDTH as f32, super::super::HEIGHT as f32);
        (0..4)
            .map(|_| {
                let col = C(0xff00_0000 | (r() * 16_777_215.0) as u32);
                let rect = Rect::new(r() * w, r() * h, 4.0 + r() * 120.0, 4.0 + r() * 60.0);
                let pts: Vec<Point> = (0..3).map(|_| Point::new(r() * w, r() * h)).collect();
                match (r() * 11.0) as u32 {
                    0 => Cmd::FillRect { rect, top: col, bottom: col, vertical: true },
                    1 => Cmd::FillRoundRect { rect, radius: r() * 12.0, top: col, bottom: col, vertical: false },
                    2 => Cmd::StrokeRoundRect { rect, radius: r() * 12.0, color: col, width: 0.5 + r() * 2.5 },
                    3 => Cmd::Line { a: pts[0], b: pts[1], color: col, width: 0.5 + r() * 2.5 },
                    4 => Cmd::StrokePoly { pts, color: col, width: 0.5 + r() * 2.5, closed: r() < 0.5 },
                    5 => Cmd::FillPoly { pts, top: col, bottom: col, diagonal: false },
                    6 => Cmd::StrokeEllipse { rect, color: col, width: 0.5 + r() * 2.5 },
                    7 => Cmd::FillEllipse { rect, top: col, bottom: col, diagonal: false },
                    8 => Cmd::StrokeArc {
                        center: pts[0],
                        radius: 2.0 + r() * 30.0,
                        from: 0.0,
                        to: 1.0 + r() * 5.0,
                        color: col,
                        width: 1.0 + r() * 2.0,
                    },
                    9 => Cmd::Text {
                        at: pts[0],
                        text: format!("L{}", (r() * 99.0) as u32),
                        color: col,
                        size: 8.0 + (r() * 6.0).floor(),
                        center: r() < 0.5,
                    },
                    _ => Cmd::Shadow { shape: Shape::Round(rect, 4.0), sigma: 1.0 + r() * 4.0, color: col },
                }
            })
            .collect()
    }

    /// One random command.
    fn random_cmd(seed: &mut u64) -> Cmd {
        random_part(seed).remove(0)
    }

    /// The scene of `parts`, and where each part starts in it.
    fn layer_of(parts: &[Vec<Cmd>]) -> (Scene, Vec<usize>) {
        let (mut scene, mut marks) = (Scene::new(), Vec::new());
        for p in parts {
            marks.push(scene.cmds.len());
            scene.cmds.extend(p.iter().cloned());
        }
        (scene, marks)
    }

    /// A patched layer equals `SceneCanvas` painting the changed layer whole: random parts change, at three scales.
    #[test]
    fn layer_patches_equal_whole_paints() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let (cw, ch) = (super::super::WIDTH as f32, super::super::HEIGHT as f32);
        for scale in PICTURE_SCALES {
            let (_, w, h) = frame_size(scale);
            let mut parts: Vec<Vec<Cmd>> = (0..24).map(|_| random_part(&mut seed)).collect();
            let mut canvas = SceneCanvas::new(cw, ch);
            let mut fast = Fast::new();
            let (scene, marks) = layer_of(&parts);
            let first = canvas.frame(scale, |dl| dl.append(scene.clone())).pixels.to_vec();
            fast.frame(1, scale, Some(&first), Scene::new(), None);
            fast.keep_layer(7, scale, w, h, scene, marks);
            let mut patched = 0;
            for step in 0..60u64 {
                match next(&mut seed) % 8 {
                    0 => {
                        let i = (next(&mut seed) % parts.len() as u64) as usize;
                        parts[i] = random_part(&mut seed);
                    }
                    1..=5 => {
                        let i = (next(&mut seed) % parts.len() as u64) as usize;
                        let j = (next(&mut seed) % 4) as usize;
                        parts[i][j] = random_cmd(&mut seed);
                    }
                    _ => {}
                }
                let (scene, marks) = layer_of(&parts);
                let expect = canvas.frame(scale, |dl| dl.append(scene.clone())).pixels.to_vec();
                let key = 100 + step;
                let got = if fast.layer_patch(7, key, scale, w, h, &scene, &marks) {
                    patched += 1;
                    fast.frame(key, scale, None, Scene::new(), None).pixels.to_vec()
                } else {
                    fast.frame(key, scale, Some(&expect), Scene::new(), None).pixels.to_vec()
                };
                fast.keep_layer(7, scale, w, h, scene, marks);
                assert!(got == expect, "step {step} at scale {scale}: the layer differs from a whole paint");
            }
            assert!(patched > 10, "{patched} of 60 steps patched at scale {scale}");
        }
    }

    /// `Fast` frames equal `SceneCanvas::frame_damaged` bit for bit: a first frame, damage of each kind,
    /// a new layer key, and a new scale.
    #[test]
    fn frames_equal_scene_canvas_bit_for_bit() {
        const A: DamageRect = DamageRect::new(20.0, 30.0, 50.0, 40.0);
        const B: DamageRect = DamageRect::new(10.3, 5.5, 89.4, 60.2);
        const C: DamageRect = DamageRect::new(18.0, 250.0, 60.3, 30.2);
        const D: DamageRect = DamageRect::new(150.0, 100.0, 30.6, 20.2);
        const E: DamageRect = DamageRect::new(80.2, 270.0, 50.5, 25.5);
        const ALL: DamageRect = DamageRect::new(0.0, 0.0, 1.0e4, 1.0e4);
        // (scale, layer key, live step, damage); None repaints the whole frame.
        let steps: [(f32, u64, u32, Option<&[DamageRect]>); 20] = [
            (1.0, 1, 0, None),
            (1.0, 1, 1, Some(&[A])),
            (1.0, 1, 2, Some(&[B, D])),
            (1.0, 1, 3, Some(&[])),
            (1.0, 2, 4, None),
            (1.0, 2, 5, Some(&[ALL])),
            (1.5, 2, 6, Some(&[A])),
            (1.5, 2, 7, Some(&[B])),
            (1.25, 2, 8, Some(&[C])),
            (1.5, 2, 9, Some(&[C, E])),
            (2.0, 2, 10, None),
            (2.0, 2, 11, Some(&[C])),
            (2.0, 2, 12, Some(&[E])),
            (1.1, 3, 13, None),
            (1.333, 3, 14, Some(&[A, E])),
            (1.75, 3, 15, Some(&[B])),
            (2.0416667, 3, 16, None),
            (2.2916667, 3, 17, Some(&[C])),
            (2.35, 3, 18, Some(&[D])),
            (2.7, 3, 19, Some(&[E])),
        ];
        let (cw, ch) = (super::super::WIDTH as f32, super::super::HEIGHT as f32);
        let (mut expect_canvas, mut layer_canvas) = (SceneCanvas::new(cw, ch), SceneCanvas::new(cw, ch));
        let mut fast = Fast::new();
        for (i, &(scale, key, step, damage)) in steps.iter().enumerate() {
            let (s, w, h) = frame_size(scale);
            let painted = (!fast.layer_ready(key, s, w, h))
                .then(|| layer_canvas.frame(scale, |dl| dl.append(layer())).pixels.to_vec());
            let scene = live(step, scale);
            let got = fast.frame(key, scale, painted.as_deref(), scene.clone(), damage).pixels.to_vec();
            let expected = expect_canvas
                .frame_damaged(scale, key, |dl| dl.append(layer()), |dl| dl.append(scene.clone()), damage)
                .pixels
                .to_vec();
            assert!(got == expected, "step {i} (scale {scale}, key {key}): Fast differs from SceneCanvas");
        }
    }
}
