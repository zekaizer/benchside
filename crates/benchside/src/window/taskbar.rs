//! The icons of our windows on Windows: from the icon of the program, in the
//! sizes for the scaling of each window's monitor.

//!
//! eframe gives the taskbar its icon only once a window of ours is active, so
//! that a window started behind another one showed the icon of Windows.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, HICON, ICON_BIG,
    ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW,
    WM_SETICON, WS_EX_TOOLWINDOW,
};
use windows_sys::core::BOOL;

/// The icon in the resources of the program, see build.rs.
const RESOURCE: u16 = 1;

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

#[derive(Default)]
struct State {
    /// The windows that have their icons, with the DPI that they are for.
    windows: HashMap<HWND, u32>,
    /// By size, kept while the program runs. `None`: the program has no icon,
    /// as a build with MSVC.
    icons: HashMap<i32, Option<HICON>>,
}

/// Give each window of this thread that has a taskbar button the icons for its
/// scaling, unless it has them. To be called in every pass: a window may be
/// new, or have moved to a monitor with another scaling.
pub fn apply() {
    STATE.with_borrow_mut(|state| {
        let now = windows();
        state.windows.retain(|window, _| now.contains(window));
        for window in now {
            let dpi = unsafe { GetDpiForWindow(window) };
            if state.windows.insert(window, dpi) == Some(dpi) {
                continue;
            }
            for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
                let size = unsafe { GetSystemMetricsForDpi(metric, dpi) };
                if let Some(icon) = state.icon(size) {
                    unsafe { SendMessageW(window, WM_SETICON, kind as usize, icon as isize) };
                }
            }
        }
    });
}

impl State {
    /// The image of the icon that is `size` pixels wide: the icon has one for
    /// each scaling.
    fn icon(&mut self, size: i32) -> Option<HICON> {
        *self.icons.entry(size).or_insert_with(|| {
            let module = unsafe { GetModuleHandleW(ptr::null()) };
            let name = RESOURCE as usize as *const u16;
            let icon = unsafe { LoadImageW(module, name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) };
            (!icon.is_null()).then_some(icon as HICON)
        })
    }
}

/// The windows of this thread that Windows gives a taskbar button: those
/// without an owner that are not tool windows.
fn windows() -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        let owned = !unsafe { GetWindow(window, GW_OWNER) }.is_null();
        let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
        if !owned && style & WS_EX_TOOLWINDOW == 0 {
            unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        }
        1
    }
    let mut list = Vec::new();
    let thread = unsafe { GetCurrentThreadId() };
    unsafe { EnumThreadWindows(thread, Some(add), (&raw mut list) as LPARAM) };
    list
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetIconInfo, HICON, ICON_BIG, ICON_SMALL, ICONINFO,
        SM_CXICON, SM_CXSMICON, SendMessageW, WM_GETICON, WS_OVERLAPPEDWINDOW,
    };
    use windows_sys::w;

    use super::*;

    /// The width of `icon`, 0 for none.
    fn width(icon: HICON) -> i32 {
        let mut info: ICONINFO = unsafe { std::mem::zeroed() };
        if icon.is_null() || unsafe { GetIconInfo(icon, &mut info) } == 0 {
            return 0;
        }
        let mut bitmap: BITMAP = unsafe { std::mem::zeroed() };
        let size = size_of::<BITMAP>() as i32;
        unsafe { GetObjectW(info.hbmColor, size, (&raw mut bitmap).cast()) };
        unsafe { DeleteObject(info.hbmColor) };
        unsafe { DeleteObject(info.hbmMask) };
        bitmap.bmWidth
    }

    fn icon(window: HWND, kind: u32) -> HICON {
        unsafe { SendMessageW(window, WM_GETICON, kind as usize, 0) as HICON }
    }

    #[test]
    fn a_window_gets_the_icons_for_its_scaling() {
        let style = WS_OVERLAPPEDWINDOW;
        let window = unsafe {
            let null = ptr::null_mut();
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!(""),
                style,
                0,
                0,
                100,
                100,
                null,
                null,
                null,
                null as _,
            )
        };
        assert!(!window.is_null());
        apply();
        let dpi = unsafe { GetDpiForWindow(window) };
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let wanted = unsafe { GetSystemMetricsForDpi(metric, dpi) };
            assert_eq!(
                width(icon(window, kind)),
                wanted,
                "icon {kind} at {dpi} dpi"
            );
        }
        // Not again, and not other ones.
        let big = icon(window, ICON_BIG);
        apply();
        assert_eq!(icon(window, ICON_BIG), big);
        unsafe { DestroyWindow(window) };
    }
}
