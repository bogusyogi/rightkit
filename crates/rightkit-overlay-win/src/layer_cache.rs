//! Caches a painter keeps between frames: the static layer under the moving parts, one derived
//! image at a time, and a blurred glow sprite.

use crate::raster::{self, Img};
use crate::{PaintCtx, Rect};

#[derive(PartialEq)]
struct LayerKey<K> {
    size: (u32, u32),
    scale: u32,
    origin: (u32, u32),
    content: K,
}

fn layer_key<K>(ctx: &PaintCtx, origin: (f32, f32), content: K) -> LayerKey<K> {
    LayerKey {
        size: ctx.pixel_size(),
        scale: ctx.scale().to_bits(),
        origin: (origin.0.to_bits(), origin.1.to_bits()),
        content,
    }
}

/// The finished pixels of a surface's static layer. Stale when the surface size, scale, origin or
/// the caller's `K` changes.
pub struct LayerCache<K> {
    layer: Option<(LayerKey<K>, Vec<u32>)>,
}

impl<K> Default for LayerCache<K> {
    fn default() -> Self {
        Self { layer: None }
    }
}

impl<K: PartialEq + Clone> LayerCache<K> {
    /// Copies the kept layer into `ctx`; `false` when the caller has to paint it and
    /// [`Self::store`] it.
    pub fn restore(&self, ctx: &mut PaintCtx, origin: (f32, f32), content: &K) -> bool {
        let key = layer_key(ctx, origin, content.clone());
        match &self.layer {
            Some((kept, pixels)) if *kept == key => {
                ctx.pixels_mut().copy_from_slice(pixels);
                true
            }
            _ => false,
        }
    }

    /// Keeps what `ctx` holds now.
    pub fn store(&mut self, ctx: &PaintCtx, origin: (f32, f32), content: K) {
        self.layer = Some((layer_key(ctx, origin, content), ctx.pixels().to_vec()));
    }
}

/// One derived value, remade when `fresh` rejects the key it was made for.
pub struct Memo<K, V> {
    entry: Option<(K, V)>,
}

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self { entry: None }
    }
}

impl<K, V> Memo<K, V> {
    pub fn get_or_make(
        &mut self,
        fresh: impl FnOnce(&K) -> bool,
        make: impl FnOnce() -> (K, V),
    ) -> &V {
        if self.entry.as_ref().is_some_and(|(key, _)| !fresh(key)) {
            self.entry = None;
        }
        &self.entry.get_or_insert_with(make).1
    }
}

/// A blurred rounded rectangle glow, rebuilt only when its device-pixel shape or colour changes.
#[derive(Default)]
pub struct GlowSprite {
    memo: Memo<([f32; 4], [f32; 4]), (Img, f32)>,
}

impl GlowSprite {
    /// Draws the glow of the `width` by `height` rectangle at (`x`, `y`), logical units, faded by
    /// `alpha`. `rgba` is straight alpha, `0.0..=1.0`.
    pub fn paint(
        &mut self,
        ctx: &mut PaintCtx,
        (x, y): (f32, f32),
        (width, height): (f32, f32),
        (radius, blur): (f32, f32),
        rgba: [f32; 4],
        alpha: f32,
    ) {
        let s = ctx.scale();
        // The width animates: a quarter device pixel is the step worth rebuilding for.
        let shape = [
            (width * s * 4.0).round() / 4.0,
            height * s,
            radius * s,
            blur * s,
        ];
        let (img, pad) = self.memo.get_or_make(
            |(kept, colour)| {
                (kept[0] - shape[0]).abs() < 0.01 && kept[1..] == shape[1..] && *colour == rgba
            },
            || {
                (
                    (shape, rgba),
                    raster::glow(width * s, height * s, radius * s, blur * s, rgba),
                )
            },
        );
        let mut faded = img.clone();
        faded.fade(alpha);
        let pad = pad / s;
        ctx.blit_rgba(
            &faded.to_rgba8(),
            faded.w as u32,
            faded.h as u32,
            Rect {
                x: f64::from(x - pad),
                y: f64::from(y - pad),
                width: f64::from(faded.w as f32 / s),
                height: f64::from(faded.h as f32 / s),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_is_restored_only_for_the_same_key() {
        let mut cache = LayerCache::<u8>::default();
        let mut ctx = PaintCtx::offscreen(2, 2, 96);
        assert!(!cache.restore(&mut ctx, (0.0, 0.0), &1));
        ctx.pixels_mut()[0] = 7;
        cache.store(&ctx, (0.0, 0.0), 1);
        ctx.pixels_mut()[0] = 0;
        assert!(cache.restore(&mut ctx, (0.0, 0.0), &1));
        assert_eq!(ctx.pixels()[0], 7);
        assert!(!cache.restore(&mut ctx, (0.0, 0.0), &2));
        assert!(!cache.restore(&mut ctx, (1.0, 0.0), &1));
    }

    #[test]
    fn a_memo_is_remade_only_when_stale() {
        let mut memo = Memo::<u8, u8>::default();
        assert_eq!(*memo.get_or_make(|_| true, || (1, 10)), 10);
        assert_eq!(*memo.get_or_make(|k| *k == 1, || (2, 20)), 10);
        assert_eq!(*memo.get_or_make(|k| *k == 2, || (2, 20)), 20);
    }
}
