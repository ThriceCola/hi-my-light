use gpui::prelude::*;
use gpui::{
    Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px, relative, rgb,
};

use crate::lamp::RearLook;
use crate::theme::{LINE, MIST, PAPER, STONE, TRACK, ghost_btn, glow_from_kelvin};

use super::{Face, HomeView};

pub fn render(this: &HomeView, cx: &mut Context<HomeView>) -> impl IntoElement {
    let (on, body, meter) = {
        let snap = this.service.read(cx);
        match this.face {
            Face::Front => {
                let on = snap.front.on;
                let kelvin = snap.front.cct.kelvin();
                let glow = if on { glow_from_kelvin(kelvin) } else { LINE };
                let level_text = format!("{:.0}", snap.front.level.percent());
                let kelvin_text = kelvin.to_string();
                let (lw, lh) = group("亮度", "000", 96.0);
                let (rw, rh) = group("色温", "0000", 96.0);
                let shift = optical_shift(lw, lh, rw, rh);
                let body = split_row(
                    shift,
                    metric("亮度", level_text, glow, true, true),
                    metric("色温", kelvin_text, glow, true, false),
                );
                (on, body, None)
            }
            Face::Rear => {
                let on = snap.rear.on;
                let motion = matches!(snap.rear.look, RearLook::Play(_));
                let audio = matches!(snap.rear.look, RearLook::Audio);
                let caption = snap.audio_caption();
                let follow = snap.audio_follow_beat;
                let lit = snap.audio_beat_lit;
                let glow = if !on {
                    LINE
                } else if audio {
                    if snap.audio_loud {
                        PAPER
                    } else if caption == "暂缓" {
                        MIST
                    } else {
                        LINE
                    }
                } else if motion {
                    PAPER
                } else {
                    snap.rear.solid.packed()
                };

                let body = if audio {
                    let text = if follow {
                        if lit { "节拍" } else { "暂缓" }
                    } else {
                        caption
                    };
                    let color = if follow && lit {
                        PAPER
                    } else if follow {
                        MIST
                    } else {
                        glow
                    };
                    let sense_text = format!("{:.0}", snap.audio_sensitivity.percent());
                    let (lw, lh) = group("音频", "正在播放", 72.0);
                    let (rw, rh) = group("灵敏", "000", 36.0);
                    let shift = optical_shift(lw, lh, rw, rh);
                    split_row(
                        shift,
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(label("音频"))
                            .child(status_line(text.to_string(), color)),
                        metric("灵敏", sense_text, PAPER, false, false),
                    )
                } else if motion {
                    let name = match snap.rear.look {
                        RearLook::Play(effect) => effect.name(),
                        _ => "",
                    };
                    let level_text = format!("{:.0}", snap.rear.level.percent());
                    let speed_text = format!("{:.0}", snap.rear.speed.percent());
                    let (lw, lh) = group("亮度", "000", 96.0);
                    let (ew, _) = group("灯效", name, 36.0);
                    let (sw, _) = group("速度", "000", 36.0);
                    let shift = optical_shift(lw, lh, ew + 12.0 + sw, 15.0 + 36.0);
                    split_row(
                        shift,
                        metric("亮度", level_text, glow, true, true),
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(metric("灯效", name.to_string(), glow, false, false))
                            .child(metric("速度", speed_text, glow, false, false)),
                    )
                } else {
                    let level_text = format!("{:.0}", snap.rear.level.percent());
                    let color_text = format!("{:06X}", snap.rear.solid.packed());
                    let (lw, lh) = group("亮度", "000", 96.0);
                    let (rw, rh) = group("颜色", &color_text, 36.0);
                    let shift = optical_shift(lw, lh, rw, rh);
                    split_row(
                        shift,
                        metric("亮度", level_text, glow, true, true),
                        metric("颜色", color_text, glow, false, false),
                    )
                };
                let meter = if audio {
                    Some((snap.audio_rms, glow))
                } else {
                    None
                };
                (on, body, meter)
            }
        }
    };

    div()
        .id("pure-readout")
        .relative()
        .flex_none()
        .w_full()
        .px_12()
        .pt_3()
        .pb_24()
        .cursor_pointer()
        .opacity(if on { 1.0 } else { 0.32 })
        .on_click(cx.listener(|this, _, _, cx| {
            this.arm_pure_confirm(cx);
            cx.notify();
        }))
        .child(div().w_full().px_10().child(body))
        .when_some(meter, |root, (rms, color)| {
            let fill = ((rms / 0.25).clamp(0.0, 1.0) * 100.0).round() as f32 / 100.0;
            root.child(
                div()
                    .id("pure-audio-meter")
                    .absolute()
                    .left(px(88.))
                    .right(px(88.))
                    .bottom(px(58.))
                    .h(px(8.))
                    .flex()
                    .justify_center()
                    .bg(rgb(TRACK))
                    .child(div().h_full().w(relative(fill)).bg(rgb(color))),
            )
        })
}

pub fn confirm_bar(cx: &mut Context<HomeView>) -> impl IntoElement {
    div()
        .id("pure-confirm-bar")
        .absolute()
        .bottom(px(14.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(ghost_btn(
            "pure-exit",
            "退出",
            false,
            cx.listener(|this, _, _, cx| {
                this.pure = false;
                this.pure_confirm = false;
                cx.notify();
            }),
        ))
}

const GAP: f32 = 64.0;
const OPTICAL_GAIN: f32 = 0.65;
const OPTICAL_MAX: f32 = 72.0;

/// 粗略估算一组读数的墨迹面积：字号、字数和换行共同决定视觉重量。
fn group(label_text: &str, value: &str, value_size: f32) -> (f32, f32) {
    let label_w = text_width(label_text, 11.0);
    let value_w = text_width(value, value_size);
    (label_w.max(value_w), 15.0 + value_size)
}

fn text_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
        .sum::<f32>()
        * size
}

/// 两组读数背靠背贴着中线，但视觉重心落在字多字大的一侧。
/// 按两侧墨迹面积的加权重心算出分界线需要偏多少，让整体光学居中。
fn optical_shift(left_w: f32, left_h: f32, right_w: f32, right_h: f32) -> f32 {
    let ml = left_w * left_h;
    let mr = right_w * right_h;
    if ml + mr <= 0.0 {
        return 0.0;
    }
    let xl = -(GAP / 2.0 + left_w / 2.0);
    let xr = GAP / 2.0 + right_w / 2.0;
    let centroid = (ml * xl + mr * xr) / (ml + mr);
    let raw = -OPTICAL_GAIN * centroid;
    OPTICAL_MAX * (raw / OPTICAL_MAX).tanh()
}

/// 左右两半各自固定在中线，向中线对齐；再按光学重心整体微移。
fn split_row(shift: f32, left: impl IntoElement, right: impl IntoElement) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_end()
        .gap_16()
        .when(shift > 0.5, |row| row.pl(px(shift * 2.0)))
        .when(shift < -0.5, |row| row.pr(px(-shift * 2.0)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_end()
                .justify_end()
                .child(left),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_end()
                .justify_start()
                .child(right),
        )
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(STONE))
        .child(text)
}

fn status_line(text: String, color: u32) -> impl IntoElement {
    div()
        .mt_1()
        .text_size(px(72.))
        .font_weight(gpui::FontWeight::BOLD)
        .line_height(px(64.))
        .text_color(rgb(color))
        .child(text)
}

fn metric(
    label_text: &'static str,
    value: String,
    color: u32,
    large: bool,
    end: bool,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .when(end, |d| d.items_end())
        .when(!end, |d| d.items_start())
        .child(label(label_text))
        .child(
            div()
                .mt_1()
                .text_size(if large { px(96.) } else { px(36.) })
                .font_weight(gpui::FontWeight::BOLD)
                .line_height(if large { px(82.) } else { px(42.) })
                .text_color(rgb(color))
                .child(value),
        )
}
