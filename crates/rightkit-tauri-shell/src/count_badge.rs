//! A count drawn as pixels, for the places Windows gives no counter of its own: the taskbar button
//! (an overlay icon) and the tray icon. macOS needs neither: the Dock has a badge and the menu bar
//! shows text beside the icon.

use std::sync::atomic::{AtomicU32, Ordering};
use tauri::image::Image;

/// Digits 0 to 9 and `+`, white on transparent, one cell each. Drawn from Inter Bold (OFL 1.1).
const DIGITS: &[u8] = include_bytes!("../assets/badge-digits.png");
const CELLS: u32 = 11;
/// The colour behind the count, as `0xRRGGBB`. White on the default red reaches 4.5:1.
static FILL: AtomicU32 = AtomicU32::new(0x00C8_322B);

/// Set the colour behind the white count on the taskbar button and the tray icon. Call it before
/// the first count is shown; keep it dark enough to read white on. macOS draws its own badge.
pub fn set_fill([r, g, b]: [u8; 3]) {
    FILL.store(u32::from_be_bytes([0, r, g, b]), Ordering::Relaxed);
}
/// Side of the overlay icon. Windows scales it to the taskbar's size.
#[cfg(any(windows, test))]
const OVERLAY_SIDE: u32 = 64;

/// What a count reads as: nothing for zero, `99+` above 99.
#[must_use]
pub fn label(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".into()),
    }
}

/// Show `count` on the app's Dock tile or taskbar button. Windows ignores Tauri's badge count, so
/// its button gets a drawn overlay.
pub(crate) fn show(window: &tauri::Window<tauri::Wry>, count: u32) -> Result<(), String> {
    #[cfg(windows)]
    let shown = window.set_overlay_icon(overlay(count)?);
    #[cfg(not(windows))]
    let shown = window.set_badge_count((count > 0).then_some(i64::from(count)));
    shown.map_err(|e| e.to_string())
}

/// Windows makes a new taskbar button, without the overlay, each time a hidden window is shown.
/// The button appears a moment after the window, so the count is put back shortly after focus.
#[cfg(windows)]
pub(crate) fn show_again(app: &tauri::AppHandle<tauri::Wry>, window_label: &str) {
    use tauri::Manager;
    let count = move |app: &tauri::AppHandle<tauri::Wry>| {
        app.state::<crate::ShellState>().notifications.badge()
    };
    if count(app) == 0 {
        return;
    }
    let (app, window_label) = (app.clone(), window_label.to_owned());
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if let Some(window) = crate::shell_window::shell_window(&app, &window_label) {
            if let Err(error) = show(&window, count(&app)) {
                eprintln!("[window] the taskbar count was not shown again: {error}");
            }
        }
    });
}

/// The taskbar overlay for `count`; `None` when there is nothing to show.
///
/// # Errors
/// The bundled digits could not be read.
#[cfg(any(windows, test))]
pub fn overlay(count: u32) -> Result<Option<Image<'static>>, String> {
    let Some(text) = label(count) else {
        return Ok(None);
    };
    let mut rgba = vec![0; (OVERLAY_SIDE * OVERLAY_SIDE * 4) as usize];
    let side = OVERLAY_SIDE as f32;
    // Three characters need the full width; the pill is lower, so it still reads as one.
    let height = if text.len() > 2 { side * 0.72 } else { side };
    let top = (side - height) / 2.0;
    draw(&mut rgba, OVERLAY_SIDE, &text, [0.0, top, side, height])?;
    Ok(Some(Image::new_owned(rgba, OVERLAY_SIDE, OVERLAY_SIDE)))
}

/// `icon` with `count` in its lower right corner; the icon as it is for zero.
///
/// # Errors
/// The icon is not square, or the bundled digits could not be read.
pub fn on_icon(icon: &Image<'_>, count: u32) -> Result<Image<'static>, String> {
    let (width, height) = (icon.width(), icon.height());
    if width != height || width == 0 {
        return Err("a count needs a square icon".into());
    }
    let mut rgba = icon.rgba().to_vec();
    if let Some(text) = label(count) {
        let side = width as f32;
        let high = side * 0.62;
        let wide = match text.len() {
            1 => high,
            2 => side * 0.8,
            _ => side,
        };
        draw(
            &mut rgba,
            width,
            &text,
            [side - wide, side - high, wide, high],
        )?;
    }
    Ok(Image::new_owned(rgba, width, height))
}

/// A filled pill in the box `[x, y, width, height]`, with `text` centred on it.
fn draw(rgba: &mut [u8], side: u32, text: &str, [x, y, w, h]: [f32; 4]) -> Result<(), String> {
    let digits = Image::from_bytes(DIGITS).map_err(|e| e.to_string())?;
    let (cell_w, cell_h) = ((digits.width() / CELLS) as f32, digits.height() as f32);
    let count = text.len() as f32;
    // The largest text that leaves room for the round ends.
    let scale = (h * 0.62 / cell_h).min(w * 0.84 / (cell_w * count));
    let (text_w, text_h) = (cell_w * count * scale, cell_h * scale);
    let (text_x, text_y) = (x + (w - text_w) / 2.0, y + (h - text_h) / 2.0);
    let cells: Vec<f32> = text
        .bytes()
        .map(|b| if b == b'+' { 10.0 } else { f32::from(b - b'0') })
        .collect();
    let radius = w.min(h) / 2.0;
    let [_, r, g, b] = FILL.load(Ordering::Relaxed).to_be_bytes();
    let fill = [r, g, b].map(f32::from);
    for py in 0..side {
        for px in 0..side {
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            // Distance to the pill's inner line gives a smooth edge.
            let nx = cx.clamp(x + radius, x + w - radius);
            let ny = cy.clamp(y + radius, y + h - radius);
            let cover = (radius - (cx - nx).hypot(cy - ny) + 0.5).clamp(0.0, 1.0);
            if cover == 0.0 {
                continue;
            }
            let (tx, ty) = ((px as f32 - text_x) / scale, (py as f32 - text_y) / scale);
            let ink = ink(&digits, &cells, [cell_w, cell_h], [tx, ty], 1.0 / scale);
            let at = ((py * side + px) * 4) as usize;
            let under = f32::from(rgba[at + 3]) / 255.0;
            let alpha = cover + under * (1.0 - cover);
            for (channel, fill) in fill.iter().enumerate() {
                let top = fill + (255.0 - fill) * ink;
                let below = f32::from(rgba[at + channel]) * under * (1.0 - cover);
                rgba[at + channel] = ((top * cover + below) / alpha).round() as u8;
            }
            rgba[at + 3] = (alpha * 255.0).round() as u8;
        }
    }
    Ok(())
}

/// How much of one output pixel the text covers: the mean of the digit pixels under it.
fn ink(digits: &Image<'_>, cells: &[f32], cell: [f32; 2], at: [f32; 2], step: f32) -> f32 {
    let samples = (step.ceil() as u32).clamp(1, 8);
    let mut sum = 0.0;
    for sy in 0..samples {
        for sx in 0..samples {
            let x = at[0] + (sx as f32 + 0.5) * step / samples as f32;
            let y = at[1] + (sy as f32 + 0.5) * step / samples as f32;
            if x < 0.0 || y < 0.0 || y >= cell[1] {
                continue;
            }
            let Some(index) = cells.get((x / cell[0]) as usize) else {
                continue;
            };
            let source_x = (index * cell[0] + x % cell[0]) as u32;
            let source = ((y as u32 * digits.width() + source_x) * 4 + 3) as usize;
            sum += f32::from(digits.rgba().get(source).copied().unwrap_or(0)) / 255.0;
        }
    }
    sum / (samples * samples) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(image: &Image<'_>, x: u32, y: u32) -> u8 {
        image.rgba()[((y * image.width() + x) * 4 + 3) as usize]
    }

    #[test]
    fn a_count_reads_as_nothing_a_number_or_99_plus() {
        assert_eq!(label(0), None);
        assert_eq!(label(1).as_deref(), Some("1"));
        assert_eq!(label(99).as_deref(), Some("99"));
        assert_eq!(label(100).as_deref(), Some("99+"));
    }

    #[test]
    fn zero_has_no_overlay_and_leaves_the_icon_alone() {
        assert!(overlay(0).unwrap().is_none());
        let icon = Image::new_owned(vec![7; 32 * 32 * 4], 32, 32);
        assert_eq!(on_icon(&icon, 0).unwrap().rgba(), icon.rgba());
    }

    #[test]
    fn the_overlay_has_white_digits_clear_corners_and_the_app_s_colour() {
        for count in [1, 8, 42, 250] {
            let image = overlay(count).unwrap().unwrap();
            assert_eq!(alpha(&image, 0, 0), 0, "{count}");
            assert_eq!(alpha(&image, 32, 32), 255, "{count}");
            assert!(image.rgba().chunks(4).any(|p| p == [255; 4]), "{count}");
            assert!(
                image.rgba().chunks(4).any(|p| p == [200, 50, 43, 255]),
                "{count}"
            );
        }
        assert_ne!(
            overlay(3).unwrap().unwrap().rgba(),
            overlay(8).unwrap().unwrap().rgba()
        );
        // The colour is one for the process, so it is changed and put back here, not in a test beside this one.
        set_fill([16, 16, 17]);
        let black = overlay(42).unwrap().unwrap();
        set_fill([200, 50, 43]);
        assert!(black.rgba().chunks(4).any(|p| p == [16, 16, 17, 255]));
        assert!(black.rgba().chunks(4).any(|p| p == [255; 4]));
    }

    #[test]
    fn a_count_on_an_icon_keeps_the_upper_left_of_the_icon() {
        let icon = Image::new_owned([9, 9, 9, 255].repeat(32 * 32), 32, 32);
        let image = on_icon(&icon, 4).unwrap();
        assert_eq!(&image.rgba()[..4], &[9, 9, 9, 255]);
        assert_ne!(image.rgba(), icon.rgba());
        assert!(on_icon(&Image::new_owned(vec![0; 8], 2, 1), 4).is_err());
    }
}
