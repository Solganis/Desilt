//! Where the window stands on the desktop, told and set by Win32 in pixels of the desktop.

#![expect(
    unsafe_code,
    reason = "Win32 handles window placement, native resizing and system animation preferences"
)]

mod resize;

use std::mem;
use std::num::NonZeroIsize;
use std::ptr;

use raw_window_handle::RawWindowHandle;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
    MonitorFromPoint, MonitorFromRect,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, GetWindowRect, SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT,
    WPF_RESTORETOMAXIMIZED,
};

use crate::settings::{Placement, Shown};

/// Pixels below the top edge of the window that lie on its bar at any scale.
const ON_THE_BAR: i32 = 16;

pub(crate) fn client_animations() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled: windows_sys::core::BOOL = 0;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the supplied live pointer.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            ptr::from_mut(&mut enabled).cast(),
            0,
        )
    };
    read != 0 && enabled != 0
}

/// A window of the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window(NonZeroIsize);

impl Window {
    /// The window behind `handle`, when it is one of Win32.
    pub fn of(handle: RawWindowHandle) -> Option<Self> {
        match handle {
            RawWindowHandle::Win32(window) => Some(Self(window.hwnd)),
            _ => None,
        }
    }

    fn hwnd(self) -> HWND {
        ptr::with_exposed_provenance_mut(self.0.get().cast_unsigned())
    }

    /// The handle is the program's own window, which lives as long as the program draws in it.
    pub fn placement(self) -> Option<Placement> {
        let mut told = untold();
        // SAFETY: the structure is ours and says its size, and a handle that is no window fails the call.
        let is_told = unsafe { GetWindowPlacement(self.hwnd(), &raw mut told) } != 0;
        let RECT {
            left,
            top,
            right,
            bottom,
        } = told.rcNormalPosition;
        let shown = shown(told.showCmd, told.flags);
        let placement = Placement::new([left, top, right, bottom], shown);
        placement.filter(|_| is_told)
    }

    /// Moves the window where it stood and leaves it hidden. Windows brings a place that is on
    /// no monitor any more onto one, but leaves one that shows in part.
    pub fn put(self, placement: Placement) -> bool {
        let [left, top, right, bottom] = placement.edges();
        let asked = WINDOWPLACEMENT {
            showCmd: SW_HIDE.cast_unsigned(),
            rcNormalPosition: RECT {
                left,
                top,
                right,
                bottom,
            },
            ..untold()
        };
        // SAFETY: as in `placement`, and the structure is only read.
        let is_put = unsafe { SetWindowPlacement(self.hwnd(), &raw const asked) != 0 };
        is_put && self.bring_the_bar_onto_a_monitor()
    }

    /// A window without a frame moves by its bar alone: one on no monitor goes to the nearest.
    fn bring_the_bar_onto_a_monitor(self) -> bool {
        let mut rect = nowhere();
        // SAFETY: the rectangle is ours, and a handle that is no window fails the call.
        let is_known = unsafe { GetWindowRect(self.hwnd(), &raw mut rect) } != 0;
        let on_the_bar = POINT {
            x: rect.left / 2 + rect.right / 2,
            y: rect.top.saturating_add(ON_THE_BAR),
        };
        // SAFETY: a question about a point, which takes nothing of ours.
        let under_the_bar = unsafe { MonitorFromPoint(on_the_bar, MONITOR_DEFAULTTONULL) };
        if !under_the_bar.is_null() {
            return is_known;
        }
        let length = u32::try_from(mem::size_of::<MONITORINFO>()).unwrap_or_default();
        let mut monitor = MONITORINFO {
            cbSize: length,
            rcMonitor: nowhere(),
            rcWork: nowhere(),
            dwFlags: 0,
        };
        // SAFETY: the rectangle is only read, and the structure is ours and says its size.
        let is_told = unsafe {
            let nearest = MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(nearest, &raw mut monitor) != 0
        };
        let work = monitor.rcWork;
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let left = rect
            .left
            .clamp(work.left, (work.right - width).max(work.left));
        let top = rect
            .top
            .clamp(work.top, (work.bottom - height).max(work.top));
        let unchanged = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let window = self.hwnd();
        // SAFETY: as in `GetWindowRect` above, and no other window is named.
        let is_moved = unsafe { SetWindowPos(window, ptr::null_mut(), left, top, 0, 0, unchanged) };
        is_known && is_told && is_moved != 0
    }
}

fn nowhere() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

fn untold() -> WINDOWPLACEMENT {
    let length = u32::try_from(mem::size_of::<WINDOWPLACEMENT>()).unwrap_or_default();
    let corner = POINT { x: -1, y: -1 };
    WINDOWPLACEMENT {
        length,
        flags: 0,
        showCmd: 0,
        ptMinPosition: corner,
        ptMaxPosition: corner,
        rcNormalPosition: nowhere(),
    }
}

/// A minimized window comes back maximized when it was before.
fn shown(show: u32, flags: u32) -> Shown {
    let was_maximized = flags & WPF_RESTORETOMAXIMIZED != 0;
    let is_maximized = show == SW_SHOWMAXIMIZED.cast_unsigned()
        || (show == SW_SHOWMINIMIZED.cast_unsigned() && was_maximized);
    if is_maximized {
        Shown::Maximized
    } else {
        Shown::Normal
    }
}

#[cfg(test)]
pub mod testing {
    use std::ptr;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows_sys::w;

    use super::*;

    /// A window of the test's thread that is never shown, destroyed when dropped.
    #[derive(Debug)]
    pub struct Hidden(pub Window);

    impl Hidden {
        pub fn new(style: WINDOW_STYLE) -> Self {
            let style = WS_OVERLAPPEDWINDOW | style;
            let nothing = ptr::null_mut();
            // SAFETY: a class of the system and a title that live as long as the program, no parent.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!("Desilt test"),
                    style,
                    100,
                    100,
                    800,
                    600,
                    nothing,
                    nothing,
                    nothing,
                    ptr::null(),
                )
            };
            let window = NonZeroIsize::new(hwnd.expose_provenance().cast_signed());
            Self(Window(window.expect("the system made no window")))
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: the window was made on this thread and is destroyed once.
            unsafe { DestroyWindow(self.0.hwnd()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{WebWindowHandle, Win32WindowHandle};
    use rstest::rstest;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, SW_SHOWNORMAL, WS_MAXIMIZE,
    };

    use super::testing::Hidden;
    use super::*;

    fn placed(edges: [i32; 4], shown: Shown) -> Placement {
        Placement::new(edges, shown).unwrap()
    }

    #[test]
    fn place_put_is_told_back_and_the_window_stays_hidden() {
        let window = Hidden::new(0);
        let asked = placed([200, 150, 1000, 750], Shown::Normal);

        let is_put = window.0.put(asked);

        // SAFETY: the window is alive until the end of the test.
        let is_visible = unsafe { IsWindowVisible(window.0.hwnd()) } != 0;
        assert!(is_put && !is_visible);
        assert_eq!(window.0.placement(), Some(asked));
    }

    /// The size of the window, and whether its bar and any of it lie on a monitor.
    fn seen(window: &Hidden) -> ((i32, i32), bool, bool) {
        let mut rect = nowhere();
        // SAFETY: the window is alive until the end of the test, and the rectangle is ours.
        unsafe { GetWindowRect(window.0.hwnd(), &raw mut rect) };
        let on_the_bar = POINT {
            x: rect.left / 2 + rect.right / 2,
            y: rect.top + ON_THE_BAR,
        };
        // SAFETY: questions that take nothing of ours but a rectangle that is only read.
        let (under_the_bar, under_it_all) = unsafe {
            let under_it_all = MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL);
            (
                MonitorFromPoint(on_the_bar, MONITOR_DEFAULTTONULL),
                under_it_all,
            )
        };
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        (size, !under_the_bar.is_null(), !under_it_all.is_null())
    }

    #[rstest]
    #[case::on_no_monitor([-30000, -30000, -29100, -29500])]
    #[case::with_only_its_bottom_on_one([200, -480, 1100, 20])]
    fn window_put_with_its_bar_on_no_monitor_is_brought_onto_one_with_its_size_and_hidden(
        #[case] edges: [i32; 4],
    ) {
        let window = Hidden::new(0);
        let before = seen(&window).0;

        let is_put = window.0.put(placed(edges, Shown::Normal));

        let (size, is_the_bar_seen, is_any_seen) = seen(&window);
        // SAFETY: the window is alive until the end of the test.
        let is_visible = unsafe { IsWindowVisible(window.0.hwnd()) } != 0;
        assert!(is_put && !is_visible);
        assert_eq!((before, size), ((800, 600), (900, 500)));
        assert!(is_the_bar_seen && is_any_seen);
    }

    #[test]
    fn window_that_shows_its_bar_in_part_is_left_where_it_was_put() {
        let window = Hidden::new(0);
        let [left, top, right, bottom] = window.0.placement().unwrap().edges();
        let shift = (right - left) / 2;
        let half_off = [left - shift, top, right - shift, bottom];

        let is_put = window.0.put(placed(half_off, Shown::Normal));

        let edges = window.0.placement().map(Placement::edges);
        assert!(is_put && seen(&window).1);
        assert_eq!(edges, Some(half_off));
    }

    #[test]
    fn window_made_maximized_is_told_so_and_a_handle_that_is_no_window_tells_nothing() {
        let maximized = Hidden::new(WS_MAXIMIZE);
        let window = maximized.0;

        let told = window.placement().map(Placement::shown);
        drop(maximized);

        assert_eq!(told, Some(Shown::Maximized));
        assert_eq!(window.placement(), None);
    }

    #[rstest]
    #[case::normal(SW_SHOWNORMAL, 0, Shown::Normal)]
    #[case::maximized(SW_SHOWMAXIMIZED, 0, Shown::Maximized)]
    #[case::minimized_from_maximized(SW_SHOWMINIMIZED, WPF_RESTORETOMAXIMIZED, Shown::Maximized)]
    #[case::minimized_from_normal(SW_SHOWMINIMIZED, 0, Shown::Normal)]
    fn window_comes_back_maximized_when_it_is_or_was_before_it_was_minimized(
        #[case] show: i32,
        #[case] flags: u32,
        #[case] expected: Shown,
    ) {
        assert_eq!(shown(show.cast_unsigned(), flags), expected);
    }

    #[test]
    fn only_a_handle_of_win32_is_a_window() {
        let hwnd = NonZeroIsize::new(0x1234).unwrap();
        let win32 = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
        let web = RawWindowHandle::Web(WebWindowHandle::new(1));

        assert_eq!(Window::of(win32), Some(Window(hwnd)));
        assert_eq!(Window::of(web), None);
    }
}
