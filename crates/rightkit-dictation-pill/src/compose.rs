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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::circle_op;
    use crate::look::PrevContent;

    const INK: Rgba = Rgba::rgb(0xff_ff_ff);

    fn scene() -> PillScene {
        PillScene {
            mode: Mode::Idle,
            label: "now".to_string(),
            cap_w: 100.0,
            cap_h: 20.0,
            hovered: false,
            clipboard_visible: false,
            hint_visible: false,
            level: 0.0,
            now_secs: 0.0,
            now_ms: 0.0,
            animations: true,
            elapsed_secs: 7,
            intro: 0.0,
            hot: HotSet::empty(),
            opacity: 1.0,
            offset_y: 0.0,
            content_alpha: 1.0,
            content_scale: 1.0,
            prev: None,
            proc_alpha: 0.5,
            copy_check: 0.25,
            copy_dim: 0.75,
        }
    }

    fn chrome() -> CapsuleChrome {
        CapsuleChrome {
            cap: VRect::new(10.0, 10.0, 100.0, 20.0),
            fill: INK,
            glow: Vec::new(),
            border: INK,
            border_width: 2.0,
        }
    }

    #[test]
    fn a_settled_scene_is_chrome_then_the_content_untouched() {
        let mut seen = Vec::new();
        let ops = compose_capsule(&scene(), chrome(), |out, view| {
            seen.push((view.label.to_string(), view.current, view.flash));
            out.push(circle_op(60.0, 20.0, 5.0, INK));
        });
        assert_eq!(seen, [("now".to_string(), true, (0.25, 0.75))]);
        assert_eq!(ops.len(), 4);
        assert!(matches!(ops[2], DrawOp::Clip(_)));
        assert_eq!(ops[3], circle_op(60.0, 20.0, 5.0, INK));
    }

    #[test]
    fn a_cross_fade_draws_the_outgoing_content_first_at_its_own_alpha() {
        let mut scene = scene();
        scene.prev = Some(PrevContent {
            mode: Mode::Recording,
            label: "old".to_string(),
            hovered: true,
            controls: true,
            elapsed_secs: 3,
            alpha: 0.5,
            scale: 1.0,
        });
        let mut seen = Vec::new();
        let ops = compose_capsule(&scene, chrome(), |out, view| {
            seen.push((view.label.to_string(), view.current, view.proc_alpha));
            out.push(circle_op(60.0, 20.0, 5.0, INK));
        });
        assert_eq!(
            seen,
            [
                ("old".to_string(), false, 1.0),
                ("now".to_string(), true, 0.5)
            ]
        );
        assert_eq!(ops[3], circle_op(60.0, 20.0, 5.0, INK.mul_alpha(0.5)));
        assert_eq!(ops[4], circle_op(60.0, 20.0, 5.0, INK));
    }

    #[test]
    fn the_pill_opacity_fades_everything() {
        let mut scene = scene();
        scene.opacity = 0.5;
        let ops = compose_capsule(&scene, chrome(), |_, _| {});
        assert!(matches!(
            ops[0],
            DrawOp::FillRRect { color, .. } if color == INK.mul_alpha(0.5)
        ));
    }
}
