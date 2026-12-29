//! Let Windows choose the cursor and start sizing before the next egui frame.

use eframe::egui::{Pos2, Rect, ResizeDirection, pos2};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, IsZoomed, WM_NCDESTROY, WM_NCHITTEST,
};

use super::Window;
use crate::chrome;

impl Window {
    pub fn enable_native_resize(self) {
        // SAFETY: the window belongs to this thread and the callback borrows no application state.
        unsafe { SetWindowSubclass(self.hwnd(), Some(resize), 0, 0) };
    }
}

unsafe extern "system" fn resize(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NCHITTEST {
        let mut rect = RECT::default();
        // SAFETY: Windows supplied a live window and the writable rectangle belongs to this call.
        let dpi = unsafe {
            if IsZoomed(hwnd) == 0 && GetWindowRect(hwnd, &raw mut rect) != 0 {
                GetDpiForWindow(hwnd)
            } else {
                0
            }
        };
        if let Some(hit) = hit_test(rect, lparam, dpi) {
            return hit;
        }
    } else if message == WM_NCDESTROY {
        // SAFETY: remove only this callback from its own window before forwarding destruction.
        unsafe { RemoveWindowSubclass(hwnd, Some(resize), id) };
    }
    // SAFETY: forward the original parameters along this window's subclass chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn hit_test(rect: RECT, position: LPARAM, dpi: u32) -> Option<LRESULT> {
    if dpi == 0 {
        return None;
    }
    // WM_NCHITTEST packs two signed desktop coordinates, including monitors left of the primary.
    let [x0, x1, y0, y1, ..] = position.to_le_bytes();
    let x = i32::from(i16::from_le_bytes([x0, x1]));
    let y = i32::from(i16::from_le_bytes([y0, y1]));
    if !(rect.left..rect.right).contains(&x) || !(rect.top..rect.bottom).contains(&y) {
        return None;
    }
    let scale = 96.0 / f32::from(u16::try_from(dpi).ok()?);
    let points = |px: i32| Some(f32::from(u16::try_from(px).ok()?) * scale);
    let local = |x: i32, y: i32| {
        Some(pos2(
            points(x.checked_sub(rect.left)?)?,
            points(y.checked_sub(rect.top)?)?,
        ))
    };
    let bounds = Rect::from_min_max(Pos2::ZERO, local(rect.right, rect.bottom)?);
    let code = match chrome::edge_at(bounds, local(x, y)?)? {
        ResizeDirection::North => HTTOP,
        ResizeDirection::NorthEast => HTTOPRIGHT,
        ResizeDirection::East => HTRIGHT,
        ResizeDirection::SouthEast => HTBOTTOMRIGHT,
        ResizeDirection::South => HTBOTTOM,
        ResizeDirection::SouthWest => HTBOTTOMLEFT,
        ResizeDirection::West => HTLEFT,
        ResizeDirection::NorthWest => HTTOPLEFT,
    };
    LRESULT::try_from(code).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::testing::Hidden;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WS_MAXIMIZE};

    fn position(x: i16, y: i16) -> LPARAM {
        (isize::from(y) << 16) | (isize::from(x) & 0xffff)
    }

    #[test]
    fn native_edges_scale_on_a_monitor_above_and_left_of_the_primary() {
        let rect = RECT {
            left: -1800,
            top: -900,
            right: -520,
            bottom: -180,
        };
        let hit = |x, y, dpi| {
            hit_test(rect, position(x, y), dpi).map(|code| u32::try_from(code).unwrap())
        };
        assert_eq!(hit(-531, -500, 96), None);
        assert_eq!(hit(-531, -500, 144), Some(HTRIGHT));
        assert_eq!(hit(-540, -200, 144), Some(HTBOTTOMRIGHT));
        assert_eq!(hit(-1778, -878, 144), Some(HTTOPLEFT));
        assert_eq!(hit(-521, -181, 0), None);
        assert_eq!(hit(-520, -180, 96), None);
    }

    #[rstest::rstest]
    #[case::resizable(0)]
    #[case::maximized(WS_MAXIMIZE)]
    fn windows_uses_custom_resize_handles_only_when_not_maximized(#[case] style: u32) {
        let hidden = Hidden::new(style);
        let hwnd = hidden.0.hwnd();
        let mut rect = RECT::default();
        // SAFETY: the hidden window and the writable rectangle live throughout this call.
        assert_ne!(unsafe { GetWindowRect(hwnd, &raw mut rect) }, 0);
        let left = i16::try_from(rect.left + 3).unwrap();
        let top = i16::try_from(rect.top + 3).unwrap();
        let right = i16::try_from(rect.right - 3).unwrap();
        let bottom = i16::try_from(rect.bottom - 3).unwrap();
        let middle = i16::midpoint(left, right);
        let center = i16::midpoint(top, bottom);
        let hit = |x, y| {
            // SAFETY: this synchronous message to our own window carries only signed coordinates.
            unsafe { SendMessageW(hwnd, WM_NCHITTEST, 0, position(x, y)) }
        };
        let original = hit(middle, center);
        let original_corner = hit(left, top);
        hidden.0.enable_native_resize();
        assert_eq!(hit(middle, center), original);
        if style == WS_MAXIMIZE {
            assert_eq!(
                hidden.0.placement().unwrap().shown(),
                crate::settings::Shown::Maximized
            );
            assert_eq!(hit(left, top), original_corner);
            return;
        }
        for (x, y, code) in [
            (left, top, HTTOPLEFT),
            (middle, top, HTTOP),
            (right, top, HTTOPRIGHT),
            (left, center, HTLEFT),
            (right, center, HTRIGHT),
            (left, bottom, HTBOTTOMLEFT),
            (middle, bottom, HTBOTTOM),
            (right, bottom, HTBOTTOMRIGHT),
        ] {
            assert_eq!(u32::try_from(hit(x, y)), Ok(code), "at {x}, {y}");
        }
    }
}
