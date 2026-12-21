//! The app icon, rendered from `assets/icon/benchside.svg`.

use eframe::egui::IconData;

#[cfg(not(target_os = "macos"))]
const PNG: &[u8] = include_bytes!("../../../../assets/icon/benchside-256.png");
/// With the margin that Dock icons have.
#[cfg(target_os = "macos")]
const PNG: &[u8] = include_bytes!("../../../../assets/icon/benchside-macos-512.png");

/// The icon of the program.
pub fn app() -> IconData {
    eframe::icon_data::from_png_bytes(PNG).expect("the embedded icon is a PNG")
}

/// The icon to give a window: on Windows none, which [`super::taskbar`] gives
/// instead and eframe then leaves alone.
pub fn window() -> IconData {
    match cfg!(windows) {
        true => IconData::default(),
        false => app(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows takes 16 and 32 px icons times its scaling, from 100 to 500 %.
    #[test]
    fn the_windows_icon_has_every_size_that_windows_takes() {
        let ico = include_bytes!("../../../../assets/icon/benchside.ico");
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        let sizes: Vec<u32> = (0..count)
            .map(|i| match ico[6 + 16 * i] {
                0 => 256,
                size => u32::from(size),
            })
            .collect();
        for percent in [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500] {
            for size in [16, 32] {
                let wanted = size * percent / 100;
                assert!(sizes.contains(&wanted), "{wanted} px for {percent} %");
            }
        }
        assert!(sizes.contains(&256));
    }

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
