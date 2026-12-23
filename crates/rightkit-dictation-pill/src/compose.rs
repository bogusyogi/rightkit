//! The capsule scene compositor: the background, glow and border, the outgoing content of a
//! cross-fade, the incoming content with its scale and alpha, and the whole-pill opacity, all as
//! [`PillScene`] describes them. Colours, sizes and what the content draws are the host's.

use crate::anim::Mode;
use crate::draw::{transform_ops, DrawOp, Rgba, VRect};
use crate::look::PillScene;
use crate::regions::HotSet;

/// What the host draws behind the content, already resolved for this frame.
#[derive(Clone, Debug)]
pub struct CapsuleChrome {
    pub cap: VRect,
    pub fill: Rgba,
    /// Drawn over the fill and under the border.
    pub glow: Vec<DrawOp>,
    pub border: Rgba,
    pub border_width: f32,
}

/// One side of the cross-fade, for the host's content painter.
#[derive(Clone, Copy, Debug)]
pub struct ContentView<'a> {
    pub mode: Mode,
    pub label: &'a str,
    pub hovered: bool,
    pub controls: bool,
    pub elapsed_secs: u32,
    pub cap_w: f32,
    pub hot: &'a HotSet,
    pub proc_alpha: f32,
    /// Copy feedback: check-mark amount and dimming.
    pub flash: (f32, f32),
    /// `false` for the outgoing content, whose controls must not become hit regions.
    pub current: bool,
}

/// The capsule's display list. `content` is called for the outgoing content (when a cross-fade
/// runs) and then for the current one.
pub fn compose_capsule(
    scene: &PillScene,
    chrome: CapsuleChrome,
    mut content: impl FnMut(&mut Vec<DrawOp>, &ContentView<'_>),
) -> Vec<DrawOp> {
    let CapsuleChrome {
        cap,
        fill,
        glow,
        border,
        border_width,
    } = chrome;
    let radius = cap.h * 0.5;
    let none_hot = HotSet::empty();
    let mut ops = vec![DrawOp::FillRRect {
        rect: cap,
        radius,
        color: fill,
    }];
    ops.extend(glow);
    ops.push(DrawOp::StrokeRRect {
        rect: cap.inset(border_width * 0.5),
        radius: (radius - border_width * 0.5).max(0.0),
        width: border_width,
        color: border,
    });
    ops.push(DrawOp::Clip(cap));

    if let Some(prev) = &scene.prev {
        let old = ContentView {
            mode: prev.mode,
            label: &prev.label,
            hovered: prev.hovered,
            controls: prev.controls,
            elapsed_secs: prev.elapsed_secs,
            cap_w: scene.cap_w,
            hot: &none_hot,
            proc_alpha: 1.0,
            flash: (0.0, 0.0),
            current: false,
        };
        let mut old_ops = Vec::new();
        content(&mut old_ops, &old);
        ops.extend(transform_ops(
            &old_ops,
            cap.cx(),
            cap.cy(),
            prev.scale,
            prev.alpha.clamp(0.0, 1.0),
            0.0,
        ));
    }
    let cur = ContentView {
        mode: scene.mode,
        label: &scene.label,
        hovered: scene.hovered,
        controls: scene.idle_controls_visible(),
        elapsed_secs: scene.elapsed_secs,
        cap_w: scene.cap_w,
        hot: &scene.hot,
        proc_alpha: scene.proc_alpha,
        flash: (scene.copy_check, scene.copy_dim),
        current: true,
    };
    let mut cur_ops = Vec::new();
    content(&mut cur_ops, &cur);
    if scene.content_alpha < 0.999 || (scene.content_scale - 1.0).abs() > 0.0005 {
        cur_ops = transform_ops(
            &cur_ops,
            cap.cx(),
            cap.cy(),
            scene.content_scale,
            scene.content_alpha.clamp(0.0, 1.0),
            0.0,
        );
    }
    ops.extend(cur_ops);

    if scene.opacity < 0.999 {
        ops = transform_ops(
            &ops,
            cap.cx(),
            cap.cy(),
            1.0,
            scene.opacity.clamp(0.0, 1.0),
            0.0,
        );
    }
    ops
}
