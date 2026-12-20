//! The app icon, rendered from `assets/icon/benchside.svg`.

use eframe::egui::IconData;

#[cfg(not(target_os = "macos"))]
const PNG: &[u8] = include_bytes!("../../../../assets/icon/benchside-256.png");
/// With the margin that Dock icons have.
#[cfg(target_os = "macos")]
const PNG: &[u8] = include_bytes!("../../../../assets/icon/benchside-macos-512.png");

/// The icon of the window (Windows, X11) or the Dock (macOS).
pub fn app() -> IconData {
    eframe::icon_data::from_png_bytes(PNG).expect("the embedded icon is a PNG")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_a_square_with_transparent_corners() {
        let icon = app();
        assert!(icon.width >= 256);
        assert_eq!(icon.width, icon.height);
        assert_eq!(icon.rgba[3], 0);
        let centre = (icon.height / 2 * icon.width + icon.width / 2) as usize;
        assert_eq!(icon.rgba[centre * 4 + 3], 255);
    }
}
