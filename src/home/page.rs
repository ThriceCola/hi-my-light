use gpui::prelude::*;
use gpui::{Context, IntoElement, ParentElement, Styled, div, px};

use super::stage::render_stage;
use super::{Face, HomeView, front, pure, rear, tabs, widgets};

pub fn render(this: &HomeView, connecting: bool, cx: &mut Context<HomeView>) -> impl IntoElement {
    let pure = this.pure;

    div()
        .id("home-page")
        .flex()
        .flex_col()
        .w_full()
        .when(pure, |page| page.flex_1().min_h(px(0.)))
        .child(render_stage(this, connecting, cx))
        .when(pure, |page| page.child(pure::render(this, cx)))
        .when(!pure, |page| {
            page.child(
                div().w_full().px_6().pt_3().pb_4().child(
                    widgets::plaque()
                        .child(tabs::render(this, cx))
                        .child(widgets::body().child(match this.face {
                            Face::Front => front::render(this, cx).into_any_element(),
                            Face::Rear => rear::render(this, cx).into_any_element(),
                        })),
                ),
            )
        })
}
