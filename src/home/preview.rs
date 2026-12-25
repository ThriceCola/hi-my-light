use std::cell::Cell;
use std::time::Instant;

use gpui::{Bounds, Pixels, Point, Window, fill, point, px, rgb, size};

use hi_my_light::{Effect, Rgb};

use crate::lamp::RearLook;
use crate::theme::{INK, glow_from_kelvin, lerp_rgb, tone};

const BAR_H: f32 = 9.0;

const DUSTY_RED: Rgb = Rgb::new(0xFF, 0x8A, 0x78);
const DUSTY_GREEN: Rgb = Rgb::new(0x6A, 0xE0, 0xA4);
const DUSTY_BLUE: Rgb = Rgb::new(0x7F, 0xB4, 0xFF);
const DUSTY_YELLOW: Rgb = Rgb::new(0xFF, 0xD6, 0x6A);
const DUSTY_CYAN: Rgb = Rgb::new(0x6A, 0xEE, 0xE8);
const DUSTY_PURPLE: Rgb = Rgb::new(0xD4, 0x9A, 0xE8);
const DUSTY_WHITE: Rgb = Rgb::new(0xFF, 0xF6, 0xEE);

#[derive(Clone, Copy)]
pub struct LampPreview {
    pub aspect: f32,
    pub front_on: bool,
    pub front_level: f32,
    pub front_kelvin: u16,
    pub rear_on: bool,
    pub rear_level: f32,
    pub rear: RearLook,
    pub phase: f32,
    pub audio_loud: bool,
    pub audio_rms: f32,
    pub audio_beat: bool,
    pub audio_length: f32,
}

struct Layout {
    bar: Bounds<Pixels>,
    bezel: Bounds<Pixels>,
    screen: Bounds<Pixels>,
    scale: f32,
}

const PITCH: i32 = 10;
const CELL: f32 = 8.0;

pub fn paint(bounds: Bounds<Pixels>, preview: LampPreview, window: &mut Window) {
    window.paint_quad(fill(bounds, rgb(INK)));

    let kelvin = glow_from_kelvin(preview.front_kelvin);
    let front = preview_gain(preview.front_on, preview.front_level);
    let aspect = preview.aspect.clamp(1.2, 2.5);
    let rear = preview_gain(preview.rear_on, preview.rear_level);
    let layout = layout(bounds, aspect);
    let sampler = RearSampler::new(preview, rear);

    paint_wall_wash(bounds, &layout, &sampler, rear, window);
    paint_monitor(bounds, &layout, kelvin, front, window);
    paint_front_bar(layout.bar, kelvin, front, layout.scale, window);
}

fn layout(canvas: Bounds<Pixels>, aspect: f32) -> Layout {
    // 纯享模式下预览区会变高，按高度把灯条、边框和留白一起放大，避免镜头比例失衡。
    let scale = (f32::from(canvas.size.height) / 160.0).clamp(1.0, 2.6);
    let pad_top = px(46. * scale);
    let bar_h = px(BAR_H * scale);
    let bezel = px(10. * scale);
    let gap = px(12. * scale);

    let max_w = (canvas.size.width - px(56.)).max(px(96.));
    let screen_top = pad_top + bar_h + gap + bezel;
    let visible = (canvas.size.height - screen_top - px(4.)).max(px(40.));
    let mut screen_h = visible / 0.25;
    let mut screen_w = screen_h * aspect;
    if screen_w > max_w {
        screen_w = max_w;
        screen_h = screen_w * (1.0 / aspect);
    }

    let screen_x = canvas.center().x - screen_w / 2.;
    let screen_y = canvas.origin.y + screen_top;
    let screen = Bounds {
        origin: point(screen_x, screen_y),
        size: size(screen_w, screen_h),
    };
    let frame = Bounds {
        origin: point(screen.origin.x - bezel, screen.origin.y - bezel),
        size: size(
            screen.size.width + bezel * 2.,
            screen.size.height + bezel * 2.,
        ),
    };
    let bar_w = screen_w * 0.82;
    let bar = Bounds {
        origin: point(canvas.center().x - bar_w / 2., canvas.origin.y + pad_top),
        size: size(bar_w, bar_h),
    };
    Layout {
        bar,
        bezel: frame,
        screen,
        scale,
    }
}

/// 协议最低一档约 1%，线性映射到预览会几乎看不见。
fn preview_gain(on: bool, percent: f32) -> f32 {
    if !on {
        return 0.0;
    }
    0.38 + (percent / 100.0).clamp(0.0, 1.0) * 0.62
}

/// 后置光取色：把灯条上的动态效果按位置 t 映射成颜色。
struct RearSampler {
    preview: LampPreview,
    rear: f32,
    phase: f32,
    beat: bool,
    audio_gain: Option<f32>,
}

impl RearSampler {
    fn new(preview: LampPreview, rear: f32) -> Self {
        let phase = match preview.rear {
            RearLook::Audio => audio_color_phase(),
            _ => preview.phase,
        };
        let beat = matches!(preview.rear, RearLook::Audio) && preview.audio_beat;
        let audio_gain = match preview.rear {
            RearLook::Audio => Some(chase_audio_gain(audio_preview_gain(
                preview.audio_rms,
                preview.audio_loud,
            ))),
            _ => None,
        };
        Self {
            preview,
            rear,
            phase,
            beat,
            audio_gain,
        }
    }

    fn sample(&self, t: f32) -> Rgb {
        let color = if self.beat {
            beat_column(self.phase, self.preview.audio_length)
        } else {
            match self.audio_gain {
                Some(gain) => audio_color(self.phase, gain),
                None => rear_rgb(
                    self.preview.rear,
                    t,
                    self.phase,
                    self.preview.audio_loud,
                    self.preview.audio_rms,
                ),
            }
        };
        let color = vivid(color);
        color.scale(0.72 + self.rear * 0.38)
    }
}

/// 后置光在深色背景上要更艳一点，把灰调的颜色往饱和度上推。
fn vivid(color: Rgb) -> Rgb {
    let (h, s, v) = color.hsv();
    if s < 0.02 {
        return color;
    }
    let s = (s * 1.35 + 0.06).min(1.0);
    let v = (v * 1.08).min(1.0);
    Rgb::from_hsv(h, s, v)
}

fn now_secs() -> f32 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f32()
}

fn hash01(cx: i32, cy: i32) -> f32 {
    let mut x = (cx as u32).wrapping_mul(0x9E37_79B1) ^ (cy as u32).wrapping_mul(0x85EB_CA77);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65536.0
}

/// 用抖动把亮度打散成像素格；每格有自己的节奏，不断地浮现又隐去。
fn paint_cell(
    origin: Point<Pixels>,
    cx: i32,
    cy: i32,
    color: u32,
    alpha: f32,
    window: &mut Window,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.004 {
        return;
    }
    let piece = Bounds {
        origin: point(
            origin.x + px((cx * PITCH) as f32),
            origin.y + px((cy * PITCH) as f32),
        ),
        size: size(px(CELL), px(CELL)),
    };
    window.paint_quad(fill(piece, tone(color, alpha)));
}

/// 两个大尺度慢波交错推移，各自带着一片密集星点扫过画面。
fn wave_field(cx: i32, cy: i32, t: f32) -> f32 {
    let x = cx as f32;
    let y = cy as f32;
    let wave_a = (x * 0.045 + y * 0.032 - t * 0.14).sin();
    let wave_b = (x * 0.036 - y * 0.042 + t * 0.10 + 1.9).sin();
    let drift = (x * 0.018 + y * 0.020 - t * 0.05 + 0.6).sin();
    // 值域压在 0.48 以上：始终保留半幅星点，波谷也绝不会空掉。
    let raw = 0.5 + 0.5 * wave_a.max(wave_b);
    (0.48 + 0.50 * raw + 0.04 * drift).clamp(0.0, 1.0)
}

fn dither_cell(
    origin: Point<Pixels>,
    cx: i32,
    cy: i32,
    intensity: f32,
    color: u32,
    peak: f32,
    window: &mut Window,
) {
    if intensity <= 0.01 {
        return;
    }
    let h = hash01(cx, cy);
    let wave = wave_field(cx, cy, now_secs());
    // 波峰处成片连在一起，波谷仍然保留一片较稀的星点，不会整片暗下去。
    let thresh = 0.22 + h * 0.50;
    let vis = ((wave - thresh) / 0.36).clamp(0.0, 1.0);
    if vis <= 0.001 {
        return;
    }
    let fade = vis * vis * (3.0 - 2.0 * vis);
    // 连续透明度 + 每格独立的微亮度噪声，不用有序抖动，避免周期性空洞。
    let noise = 0.78 + 0.22 * hash01(cx + 131, cy + 977);
    let alpha = (intensity * peak * fade * (0.6 + 0.4 * wave) * noise).clamp(0.0, 1.0);
    if alpha <= 0.004 {
        return;
    }
    paint_cell(origin, cx, cy, color, alpha, window);
}

/// 后置光打在灯条后面的墙上：以灯条为中心向上/向两侧晕开，由抖动像素组成。
fn paint_wall_wash(
    canvas: Bounds<Pixels>,
    layout: &Layout,
    sampler: &RearSampler,
    rear: f32,
    window: &mut Window,
) {
    if rear < 0.01 {
        return;
    }

    let cols = (f32::from(canvas.size.width) / PITCH as f32).floor() as i32;
    let rows = (f32::from(canvas.size.height) / PITCH as f32).floor() as i32;
    let origin = canvas.origin;
    let ox = f32::from(origin.x);
    let oy = f32::from(origin.y);
    let mid = f32::from(layout.bar.center().x) - ox;
    let bar_cy = f32::from(layout.bar.center().y) - oy;
    let bar_x = f32::from(layout.bar.origin.x) - ox;
    let bar_w = f32::from(layout.bar.size.width);
    let scale = layout.scale;
    let above = bar_cy + 4.0 * scale;
    let below = 46.0 * scale;
    let span = bar_w * 1.42;
    let bezel_x = f32::from(layout.bezel.origin.x) - ox;
    let bezel_y = f32::from(layout.bezel.origin.y) - oy;
    let bezel_w = f32::from(layout.bezel.size.width);

    for cy in 0..rows {
        let ymid = cy as f32 * PITCH as f32 + PITCH as f32 / 2.0;
        if ymid > bar_cy + below {
            break;
        }
        let fy = if ymid <= bar_cy {
            (1.0 - (bar_cy - ymid) / above).max(0.0).powf(1.9)
        } else {
            (1.0 - (ymid - bar_cy) / below).max(0.0).powf(2.4) * 0.8
        };
        if fy <= 0.001 {
            continue;
        }
        for cx in 0..cols {
            let xmid = cx as f32 * PITCH as f32 + PITCH as f32 / 2.0;
            let dx = (xmid - mid).abs() / (span / 2.0);
            if dx >= 1.0 {
                continue;
            }
            let fx = (1.0 - dx).powf(1.5);
            // 灯体后面的墙被显示器挡住，只让两侧透出一点。
            let in_monitor =
                xmid > bezel_x - 2.0 && xmid < bezel_x + bezel_w + 2.0 && ymid > bezel_y - 1.0;
            if in_monitor {
                continue;
            }
            let lamp_t = ((xmid - bar_x) / bar_w).clamp(0.0, 1.0);
            let color = sampler.sample(lamp_t).packed();
            let intensity = fy * fx * (0.52 + rear * 0.66);
            dither_cell(origin, cx, cy, intensity, color, 0.95, window);
        }
    }
}

fn paint_monitor(
    canvas: Bounds<Pixels>,
    layout: &Layout,
    kelvin: u32,
    front: f32,
    window: &mut Window,
) {
    let bezel = layout.bezel;
    window.paint_quad(fill(bezel, rgb(0x0B0B0F)));
    let top_strip = Bounds {
        origin: bezel.origin,
        size: size(bezel.size.width, px(1.)),
    };
    window.paint_quad(fill(top_strip, rgb(0x1B1B22)));
    let left_strip = Bounds {
        origin: point(bezel.origin.x, bezel.origin.y + px(1.)),
        size: size(px(1.), bezel.size.height - px(1.)),
    };
    window.paint_quad(fill(left_strip, rgb(0x131318)));
    let right_strip = Bounds {
        origin: point(
            bezel.origin.x + bezel.size.width - px(1.),
            bezel.origin.y + px(1.),
        ),
        size: size(px(1.), bezel.size.height - px(1.)),
    };
    window.paint_quad(fill(right_strip, rgb(0x15151B)));
    window.paint_quad(fill(layout.screen, rgb(0x07070A)));

    let ox = f32::from(canvas.origin.x);
    let oy = f32::from(canvas.origin.y);
    let screen_x = f32::from(layout.screen.origin.x) - ox;
    let screen_y = f32::from(layout.screen.origin.y) - oy;
    let screen_w = f32::from(layout.screen.size.width);
    let screen_h = f32::from(layout.screen.size.height);

    if front > 0.01 {
        let canvas_h = f32::from(canvas.size.height);
        let wash_h = (screen_h * 0.64).min(canvas_h - screen_y).max(0.0);
        let cols = (screen_w / PITCH as f32).floor() as i32;
        let rows = (wash_h / PITCH as f32).ceil() as i32;
        let grid_x = screen_x + (screen_w - cols as f32 * PITCH as f32) / 2.0;
        let grid_origin = point(canvas.origin.x + px(grid_x), canvas.origin.y + px(screen_y));
        let grid_w = cols as f32 * PITCH as f32;
        for cy in 0..rows {
            let ymid = cy as f32 * PITCH as f32 + PITCH as f32 / 2.0;
            let t = (ymid / wash_h).clamp(0.0, 1.0);
            let fy = (1.0 - t).powf(2.6);
            for cx in 0..cols {
                let xmid = cx as f32 * PITCH as f32 + PITCH as f32 / 2.0;
                let u = xmid / grid_w;
                let hx = 0.70 + 0.30 * (-((u - 0.5).powi(2)) / 0.07).exp();
                let intensity = fy * hx * (0.30 + front * 0.66);
                dither_cell(grid_origin, cx, cy, intensity, kelvin, 0.58, window);
            }
        }

        // 显示器顶边被灯条打亮的一排像素块。
        let n = 16;
        let scale = layout.scale;
        let bezel_w = f32::from(bezel.size.width);
        let rim_w = bezel_w - 20.0 * scale;
        let bezel_x = f32::from(bezel.origin.x) - ox;
        let bezel_y = f32::from(bezel.origin.y) - oy;
        for i in 0..n {
            let u = (i as f32 + 0.5) / n as f32;
            let a = (0.05 + 0.26 * front) * (std::f32::consts::PI * u).sin().max(0.0).powf(1.2);
            if a <= 0.025 {
                continue;
            }
            let x = bezel_x + 10.0 * scale + rim_w * i as f32 / n as f32;
            let piece = Bounds {
                origin: point(px(ox + x), px(oy + bezel_y)),
                size: size(px(rim_w / n as f32 - 1.0), px(1.)),
            };
            window.paint_quad(fill(piece, tone(kelvin, a)));
        }

        let hot = Bounds {
            origin: point(px(ox + screen_x), px(oy + screen_y)),
            size: size(px(screen_w), px(1.)),
        };
        window.paint_quad(fill(hot, tone(kelvin, 0.10 + 0.22 * front)));
    }
}

fn paint_front_bar(bar: Bounds<Pixels>, kelvin: u32, front: f32, scale: f32, window: &mut Window) {
    if front > 0.01 {
        let layers = [
            (34.0, 17.0, 0.028 + 0.030 * front),
            (24.0, 12.0, 0.038 + 0.036 * front),
            (15.0, 8.0, 0.052 + 0.046 * front),
            (7.0, 4.5, 0.075 + 0.060 * front),
        ];
        for (ex, ey, a) in layers {
            let ex = ex * scale;
            let ey = ey * scale;
            let halo = Bounds {
                origin: point(bar.origin.x - px(ex), bar.origin.y - px(ey)),
                size: size(
                    bar.size.width + px(ex * 2.0),
                    bar.size.height + px(ey * 2.0),
                ),
            };
            window.paint_quad(fill(halo, tone(kelvin, a.clamp(0.0, 1.0))));
        }
    }

    let steps = 18;
    let left = lerp_rgb(0xE8A060, kelvin, 0.45);
    let mid = lerp_rgb(kelvin, 0xFFFFFF, 0.20);
    let right = lerp_rgb(0x9FC4FF, kelvin, 0.45);
    let lit = 0.42 + front * 0.58;
    for i in 0..steps {
        let t = (i as f32 + 0.5) / steps as f32;
        let grad = if t < 0.5 {
            lerp_rgb(left, mid, t * 2.0)
        } else {
            lerp_rgb(mid, right, (t - 0.5) * 2.0)
        };
        let color = if front > 0.01 {
            lerp_rgb(0x202026, grad, lit)
        } else {
            0x1C1C21
        };
        let x = bar.origin.x + bar.size.width * (i as f32 / steps as f32);
        let w = (bar.size.width / steps as f32 - px(1.5)).max(px(1.));
        let piece = Bounds {
            origin: point(x, bar.origin.y),
            size: size(w, bar.size.height),
        };
        window.paint_quad(fill(piece, rgb(color)));
    }
}

fn rear_rgb(look: RearLook, t: f32, phase: f32, loud: bool, rms: f32) -> Rgb {
    match look {
        RearLook::Solid(rgb) => rgb,
        RearLook::Play(effect) => effect_rgb(effect, t, phase),
        RearLook::Audio => audio_level(phase, rms, loud),
    }
}

pub fn period_ms(look: RearLook, speed: f32) -> u64 {
    let s = speed.clamp(0.0, 100.0) / 100.0;
    let tween = |slow: f32, fast: f32| (slow + (fast - slow) * s).round() as u64;
    match look {
        RearLook::Solid(_) => tween(18000.0, 8000.0),
        RearLook::Audio => 28000,
        RearLook::Play(effect) => match effect {
            Effect::RainbowEnergy | Effect::RainbowJump | Effect::RgbJump | Effect::YcmJump => {
                tween(7200.0, 2800.0)
            }
            Effect::RainbowStrobe | Effect::RgbStrobe | Effect::YcmStrobe => tween(5600.0, 2200.0),
            Effect::SevenFade
            | Effect::RedYellowFade
            | Effect::RedPurpleFade
            | Effect::GreenCyanFade
            | Effect::GreenYellowFade
            | Effect::BluePurpleFade => tween(16000.0, 7000.0),
            Effect::RainbowBrushFwd
            | Effect::RainbowBrushRev
            | Effect::RgbBrushFwd
            | Effect::RgbBrushRev
            | Effect::YcmBrushFwd
            | Effect::YcmBrushRev
            | Effect::RainbowBrushClose
            | Effect::RainbowBrushOpen
            | Effect::RgbBrushClose
            | Effect::RgbBrushOpen
            | Effect::YcmBrushClose
            | Effect::YcmBrushOpen => tween(14000.0, 6000.0),
            _ => tween(18000.0, 8000.0),
        },
    }
}

fn effect_rgb(effect: Effect, t: f32, phase: f32) -> Rgb {
    let p = phase.rem_euclid(1.0);
    let u = t.rem_euclid(1.0);
    let pal = palette(effect);
    match effect {
        Effect::AutoLoop | Effect::RainbowFwd => chroma_chase(pal, u, p, false),
        Effect::RainbowRev => chroma_chase(pal, u, p, true),
        Effect::RainbowEnergy | Effect::RainbowJump | Effect::RgbJump | Effect::YcmJump => {
            jump(pal, p)
        }
        Effect::RainbowStrobe | Effect::RgbStrobe | Effect::YcmStrobe => strobe(pal, p),
        Effect::SevenFade
        | Effect::RedYellowFade
        | Effect::RedPurpleFade
        | Effect::GreenCyanFade
        | Effect::GreenYellowFade
        | Effect::BluePurpleFade => fade_cycle(pal, p),
        Effect::RedHorse
        | Effect::GreenHorse
        | Effect::BlueHorse
        | Effect::YellowHorse
        | Effect::CyanHorse
        | Effect::PurpleHorse
        | Effect::WhiteHorse => {
            let color = horse_color(effect);
            let d = wrap_dist(u, p);
            color.scale((1.0 - d * 5.0).clamp(0.06, 1.0))
        }
        Effect::RainbowFollowFwd | Effect::RgbFollowFwd | Effect::YcmFollowFwd => {
            follow(pal, u, p, false)
        }
        Effect::RainbowFollowRev | Effect::RgbFollowRev | Effect::YcmFollowRev => {
            follow(pal, u, p, true)
        }
        Effect::RainbowDriftFwd | Effect::RgbDriftFwd | Effect::YcmDriftFwd => {
            drift(pal, u, p, false)
        }
        Effect::RainbowDriftRev | Effect::RgbDriftRev | Effect::YcmDriftRev => {
            drift(pal, u, p, true)
        }
        Effect::RainbowBrushFwd | Effect::RgbBrushFwd | Effect::YcmBrushFwd => {
            brush(pal, u, p, false)
        }
        Effect::RainbowBrushRev | Effect::RgbBrushRev | Effect::YcmBrushRev => {
            brush(pal, u, p, true)
        }
        Effect::RainbowBrushClose | Effect::RgbBrushClose | Effect::YcmBrushClose => {
            curtain(brush(pal, u, p, false), u, p, true)
        }
        Effect::RainbowBrushOpen | Effect::RgbBrushOpen | Effect::YcmBrushOpen => {
            curtain(brush(pal, u, p, false), u, p, false)
        }
    }
}

/// 幻彩：同时约三色，每个灯单元都渐变到下一色，不是整块纯色。
fn chroma_chase(pal: &[Rgb], u: f32, p: f32, rev: bool) -> Rgb {
    let x = three_band(u, p, rev, pal.len());
    let i = wrap_index(x.floor() as i32, pal.len());
    let j = wrap_index(i as i32 + 1, pal.len());
    pal[i].lerp(pal[j], x.fract())
}

/// 追光：同时三色硬切，各约占三分之一；下一色接调色板顺序。
fn follow(pal: &[Rgb], u: f32, p: f32, rev: bool) -> Rgb {
    sample_step(pal, three_band(u, p, rev, pal.len()))
}

/// 飘动：相邻光单元直接是下一个颜色。
fn drift(pal: &[Rgb], u: f32, p: f32, rev: bool) -> Rgb {
    let cells = 15.0;
    sample_step(pal, along(u, p, rev) * cells)
}

fn jump(pal: &[Rgb], p: f32) -> Rgb {
    sample_step(pal, p * pal.len() as f32)
}

fn strobe(pal: &[Rgb], p: f32) -> Rgb {
    let on = (p * pal.len() as f32 * 2.0).fract() < 0.55;
    if on {
        jump(pal, p)
    } else {
        Rgb::new(0x18, 0x14, 0x10)
    }
}

/// 渐变：同一色由明到暗，灭掉后再换下一色。
fn fade_cycle(pal: &[Rgb], p: f32) -> Rgb {
    let x = p * pal.len() as f32;
    let i = wrap_index(x.floor() as i32, pal.len());
    pal[i].scale((1.0 - x.fract()).clamp(0.04, 1.0))
}

/// 刷色：本色追着淡亮版刷过去，刷完跳下一色。正向往左，反向往右。
fn brush(pal: &[Rgb], u: f32, p: f32, rev: bool) -> Rgb {
    let n = pal.len() as f32;
    let x = p * n;
    let i = wrap_index(x.floor() as i32, pal.len());
    let f = x.fract();
    let deep = shade(pal[i]);
    let light = wash(pal[i]);
    let head = if rev { f } else { 1.0 - f };
    let mix = ((u - head) / 0.12 + 0.5).clamp(0.0, 1.0);
    if rev {
        deep.lerp(light, mix)
    } else {
        light.lerp(deep, mix)
    }
}

fn curtain(color: Rgb, u: f32, p: f32, close: bool) -> Rgb {
    let from_center = (u - 0.5).abs() * 2.0;
    let open = if close { 1.0 - p } else { p };
    if from_center <= open {
        color
    } else {
        color.scale(0.08)
    }
}

fn shade(color: Rgb) -> Rgb {
    color.scale(0.38)
}

fn wash(color: Rgb) -> Rgb {
    color.lerp(Rgb::new(0xFF, 0xF8, 0xF0), 0.55)
}

fn along(u: f32, p: f32, rev: bool) -> f32 {
    if rev {
        (u - p).rem_euclid(1.0)
    } else {
        (u + p).rem_euclid(1.0)
    }
}

fn three_band(u: f32, p: f32, rev: bool, n: usize) -> f32 {
    let pos = if rev { 1.0 - u } else { u };
    pos * 3.0 + p * n as f32
}

fn sample_step(pal: &[Rgb], x: f32) -> Rgb {
    pal[wrap_index(x.floor() as i32, pal.len())]
}

fn wrap_index(i: i32, n: usize) -> usize {
    let n = n as i32;
    (((i % n) + n) % n) as usize
}

/// 声控在滚或停。灯上没有按 RGB 上色这一档，预览也不分成两种颜色。
fn beat_column(phase: f32, length: f32) -> Rgb {
    if length <= 0.02 {
        return Rgb::BLACK;
    }
    audio_color(phase, 1.0)
}

/// 整条同色，颜色慢慢过渡；响度只改亮度。
fn audio_level(phase: f32, rms: f32, loud: bool) -> Rgb {
    audio_color(phase, audio_target_gain(rms, loud))
}

fn audio_target_gain(rms: f32, loud: bool) -> f32 {
    let level = (rms / 0.25).clamp(0.0, 1.0);
    if loud {
        0.12 + level * 0.88
    } else {
        level * 0.5
    }
}

/// 预览用的响度亮度：保留明亮的峰值，同时拉开安静到大声的亮度范围。
fn audio_preview_gain(rms: f32, loud: bool) -> f32 {
    let base = audio_target_gain(rms, loud);
    if loud {
        0.18 + 0.82 * base.powf(0.8)
    } else {
        0.06 + 0.70 * base.powf(0.9)
    }
}

fn audio_color(phase: f32, gain: f32) -> Rgb {
    let pal = [
        DUSTY_RED,
        DUSTY_GREEN,
        DUSTY_BLUE,
        DUSTY_YELLOW,
        DUSTY_CYAN,
        DUSTY_PURPLE,
        DUSTY_WHITE,
    ];
    let cycle = phase.rem_euclid(1.0) * pal.len() as f32;
    let i = wrap_index(cycle.floor() as i32, pal.len());
    let j = wrap_index(i as i32 + 1, pal.len());
    pal[i].lerp(pal[j], cycle.fract()).scale(gain)
}

fn chase_gain(prev: f32, target: f32, dt: f32) -> f32 {
    let speed = if target >= prev { 5.0 } else { 3.5 };
    let step = speed * dt.max(0.0);
    let delta = target - prev;
    if delta.abs() <= step {
        target
    } else {
        prev + delta.signum() * step
    }
}

fn chase_audio_gain(target: f32) -> f32 {
    thread_local! {
        static STATE: Cell<Option<(Instant, f32)>> = const { Cell::new(None) };
    }
    STATE.with(|slot| {
        let now = Instant::now();
        let next = match slot.get() {
            None => chase_gain(0.0, target, 1.0 / 60.0),
            Some((prev_at, prev)) => {
                let dt = now
                    .saturating_duration_since(prev_at)
                    .as_secs_f32()
                    .min(1.0 / 30.0);
                chase_gain(prev, target, dt)
            }
        };
        slot.set(Some((now, next)));
        next
    })
}

fn audio_color_phase() -> f32 {
    const PERIOD_S: f32 = 28.0;
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = ORIGIN.get_or_init(std::time::Instant::now);
    (start.elapsed().as_secs_f32() / PERIOD_S).fract()
}

fn wrap_dist(a: f32, b: f32) -> f32 {
    (a - b)
        .abs()
        .min((a - b + 1.0).abs())
        .min((a - b - 1.0).abs())
}

fn horse_color(effect: Effect) -> Rgb {
    match effect {
        Effect::RedHorse => DUSTY_RED,
        Effect::GreenHorse => DUSTY_GREEN,
        Effect::BlueHorse => DUSTY_BLUE,
        Effect::YellowHorse => DUSTY_YELLOW,
        Effect::CyanHorse => DUSTY_CYAN,
        Effect::PurpleHorse => DUSTY_PURPLE,
        Effect::WhiteHorse => DUSTY_WHITE,
        _ => DUSTY_BLUE,
    }
}

fn palette(effect: Effect) -> &'static [Rgb] {
    const SEVEN: [Rgb; 7] = [
        DUSTY_RED,
        DUSTY_GREEN,
        DUSTY_BLUE,
        DUSTY_YELLOW,
        DUSTY_CYAN,
        DUSTY_PURPLE,
        DUSTY_WHITE,
    ];
    const RGB: [Rgb; 3] = [DUSTY_RED, DUSTY_GREEN, DUSTY_BLUE];
    const YCM: [Rgb; 3] = [DUSTY_YELLOW, DUSTY_CYAN, DUSTY_PURPLE];
    const RED_YELLOW: [Rgb; 2] = [DUSTY_RED, DUSTY_YELLOW];
    const RED_PURPLE: [Rgb; 2] = [DUSTY_RED, DUSTY_PURPLE];
    const GREEN_CYAN: [Rgb; 2] = [DUSTY_GREEN, DUSTY_CYAN];
    const GREEN_YELLOW: [Rgb; 2] = [DUSTY_GREEN, DUSTY_YELLOW];
    const BLUE_PURPLE: [Rgb; 2] = [DUSTY_BLUE, DUSTY_PURPLE];
    match effect {
        Effect::RgbJump
        | Effect::RgbStrobe
        | Effect::RgbFollowFwd
        | Effect::RgbFollowRev
        | Effect::RgbDriftFwd
        | Effect::RgbDriftRev
        | Effect::RgbBrushFwd
        | Effect::RgbBrushRev
        | Effect::RgbBrushClose
        | Effect::RgbBrushOpen => &RGB,
        Effect::YcmJump
        | Effect::YcmStrobe
        | Effect::YcmFollowFwd
        | Effect::YcmFollowRev
        | Effect::YcmDriftFwd
        | Effect::YcmDriftRev
        | Effect::YcmBrushFwd
        | Effect::YcmBrushRev
        | Effect::YcmBrushClose
        | Effect::YcmBrushOpen => &YCM,
        Effect::RedYellowFade => &RED_YELLOW,
        Effect::RedPurpleFade => &RED_PURPLE,
        Effect::GreenCyanFade => &GREEN_CYAN,
        Effect::GreenYellowFade => &GREEN_YELLOW,
        Effect::BluePurpleFade => &BLUE_PURPLE,
        _ => &SEVEN,
    }
}

#[cfg(test)]
mod tests {
    use super::{audio_level, beat_column, chase_gain, preview_gain};
    use hi_my_light::Rgb;

    fn luma(rms: f32, loud: bool) -> u16 {
        let c = audio_level(0.0, rms, loud);
        u16::from(c.r) + u16::from(c.g) + u16::from(c.b)
    }

    #[test]
    fn lowest_on_is_still_visible() {
        assert!(preview_gain(true, 1.0) >= 0.38);
        assert_eq!(preview_gain(true, 100.0), 1.0);
        assert_eq!(preview_gain(false, 100.0), 0.0);
    }

    #[test]
    fn audio_is_uniform_across_the_bar() {
        use super::rear_rgb;
        use crate::lamp::RearLook;
        let look = RearLook::Audio;
        assert_eq!(
            rear_rgb(look, 0.05, 0.3, true, 0.12),
            rear_rgb(look, 0.95, 0.3, true, 0.12)
        );
    }

    #[test]
    fn audio_color_shifts_with_phase() {
        let a = audio_level(0.0, 0.2, true);
        let b = audio_level(0.5, 0.2, true);
        assert_ne!(a, b);
    }

    #[test]
    fn beat_preview_is_on_or_off() {
        let rolling = beat_column(0.2, 1.0);
        assert_ne!(rolling, Rgb::BLACK);
        assert_eq!(beat_column(0.2, 0.0), Rgb::BLACK);
        assert_eq!(rolling, beat_column(0.2, 0.4));
    }

    #[test]
    fn audio_brighter_when_louder() {
        let floor = luma(0.0, false);
        let peak = luma(0.25, true);
        assert_eq!(floor, 0);
        assert!(peak > 0);
    }

    #[test]
    fn audio_gain_chases_target() {
        let mut gain = 0.0;
        for _ in 0..8 {
            gain = chase_gain(gain, 1.0, 1.0 / 60.0);
        }
        assert!(gain > 0.4);
        assert!(gain < 1.0);
        let mut down = 1.0;
        for _ in 0..8 {
            down = chase_gain(down, 0.0, 1.0 / 60.0);
        }
        assert!(down < 0.7);
        assert!(down > 0.0);
        for _ in 0..80 {
            down = chase_gain(down, 0.0, 1.0 / 60.0);
        }
        assert_eq!(down, 0.0);
        assert_eq!(chase_gain(0.8, 0.8, 1.0), 0.8);
    }
}
