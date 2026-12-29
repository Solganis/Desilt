//! Reclaim free heap blocks and cold pages when the window settles.

#![expect(
    unsafe_code,
    reason = "Windows manages process heaps and the working set through Win32"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use std::time::Instant;

use eframe::egui::Context;

use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows_sys::Win32::System::SystemServices::{
    HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

/// A second after it hid a window draws no more: trimmed then 4 MiB stay, trimmed at once 12 MiB.
const SETTLE: Duration = Duration::from_secs(1);

/// The result reports only whether Windows accepted the working set request.
pub fn release() -> bool {
    release_if(|| true)
}

fn release_if(still_idle: impl Fn() -> bool) -> bool {
    if !still_idle() {
        return false;
    }
    let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: a null handle selects this process's heaps. The initialized options live through the call.
    unsafe {
        HeapSetInformation(
            std::ptr::null_mut(),
            HeapOptimizeResources,
            (&raw const options).cast(),
            size_of_val(&options),
        );
    }
    // The window can reappear while Windows is reclaiming free heap blocks.
    if !still_idle() {
        return false;
    }
    // SAFETY: the pseudo-handle of the running process is always valid, and no buffer is handed over.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) != 0 }
}

#[derive(Debug, Default)]
pub enum Rest {
    #[default]
    Pending,
    Waiting(Instant),
    Done,
}

impl Rest {
    /// One pass after startup, a job or a dialog. Ordinary frames never restart a completed pass.
    pub fn due(&mut self, context: &Context, busy: bool) -> bool {
        if busy {
            *self = Self::Pending;
            return false;
        }
        if matches!(self, Self::Done) {
            return false;
        }
        let active = context.input(|input| {
            !input.raw.events.is_empty()
                || input.pointer.any_down()
                || input.pointer.is_moving()
                || input.smooth_scroll_delta != eframe::egui::Vec2::ZERO
                || !input.keys_down.is_empty()
        });
        let now = Instant::now();
        let since = if let Self::Waiting(since) = self
            && !active
        {
            *since
        } else {
            *self = Self::Waiting(now);
            now
        };
        let remaining = SETTLE.saturating_sub(now.duration_since(since));
        if remaining.is_zero() {
            *self = Self::Done;
            return true;
        }
        context.request_repaint_after(remaining);
        false
    }
}

/// Releases the memory once a window that hid has settled. `moves` counts every time the window
/// hides or shows, and a window that moved again in the meantime is left alone.
pub fn release_once_settled(moves: Arc<AtomicU64>) {
    release_after(SETTLE, moves);
}

/// Nothing when the system gives no thread, and then nothing is released.
fn release_after(wait: Duration, moves: Arc<AtomicU64>) -> Option<JoinHandle<bool>> {
    let seen = moves.load(Ordering::Relaxed);
    let settled = move || {
        thread::sleep(wait);
        release_if(|| moves.load(Ordering::Relaxed) == seen)
    };
    thread::Builder::new().spawn(settled).ok()
}

#[cfg(test)]
mod tests {
    use std::mem;

    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };

    use super::*;

    #[test]
    fn early_activity_defers_the_pass_and_quiet_frames_do_not_rearm_it() {
        let context = Context::default();
        let mut rest = Rest::default();
        assert!(!rest.due(&context, false));
        assert!(!rest.due(&context, true));
        assert!(matches!(rest, Rest::Pending));
        assert!(!rest.due(&context, false));
        assert!(matches!(rest, Rest::Waiting(_)));
        rest = Rest::Waiting(Instant::now().checked_sub(SETTLE).unwrap());
        assert!(rest.due(&context, false));
        assert!(!rest.due(&context, false));
        assert!(!rest.due(&context, true));
        assert!(matches!(rest, Rest::Pending));
    }

    #[test]
    fn a_key_pressed_and_released_in_the_same_frame_postpones_reclaim() {
        use eframe::egui::{Event, Key, Modifiers, RawInput};

        let context = Context::default();
        let events = [true, false].map(|pressed| Event::Key {
            key: Key::A,
            pressed,
            physical_key: None,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let input = RawInput {
            events: events.into(),
            ..Default::default()
        };
        let mut rest = Rest::Waiting(Instant::now().checked_sub(SETTLE).unwrap());
        let mut output = context.run_ui(input, |ui| {
            ui.input_mut(|input| input.events.clear());
            assert!(!rest.due(ui.ctx(), false));
        });
        output.textures_delta.clear();
        assert!(matches!(rest, Rest::Waiting(_)));
    }

    #[test]
    fn holding_a_key_across_quiet_frames_restarts_the_idle_interval() {
        let context = Context::default();
        context.input_mut(|input| {
            input.keys_down.insert(eframe::egui::Key::Space);
        });
        let started = Instant::now();
        let mut rest = Rest::Waiting(started.checked_sub(SETTLE).unwrap());
        assert!(!rest.due(&context, false));
        assert!(matches!(rest, Rest::Waiting(since) if since >= started));
        context.input_mut(|input| input.keys_down.clear());
        assert!(!rest.due(&context, false));
        rest = Rest::Waiting(Instant::now().checked_sub(SETTLE).unwrap());
        assert!(rest.due(&context, false));
    }

    #[rstest::rstest]
    #[case::already_visible(0, false, 1)]
    #[case::restored_during_heap_reclaim(1, false, 2)]
    #[case::still_hidden(2, true, 2)]
    fn reclaim_checks_visibility_before_each_request(
        #[case] idle_checks: usize,
        #[case] expected: bool,
        #[case] calls: usize,
    ) {
        let checks = std::cell::Cell::new(0);
        let released = release_if(|| checks.replace(checks.get() + 1) < idle_checks);
        assert_eq!(released, expected);
        assert_eq!(checks.get(), calls);
    }

    /// The bytes of this process that are in memory at the moment.
    fn in_memory() -> usize {
        let size = u32::try_from(mem::size_of::<PROCESS_MEMORY_COUNTERS>()).unwrap_or_default();
        // SAFETY: the counters are plain numbers that may all be zero, and the call is told their size.
        let (is_told, counters) = unsafe {
            let mut counters: PROCESS_MEMORY_COUNTERS = mem::zeroed();
            let is_told = K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size);
            (is_told != 0, counters)
        };
        assert!(
            is_told,
            "the system did not say how much memory the test holds"
        );
        counters.WorkingSetSize
    }

    #[test]
    fn release_takes_what_the_program_holds_out_of_memory_and_loses_none_of_it() {
        const HELD: usize = 32 << 20;
        let held = vec![1_u8; HELD];
        let before = in_memory();

        let is_released = release();
        let after = in_memory();

        assert!(is_released && before >= HELD, "{before}");
        assert!(after < before - HELD / 2, "{before} then {after}");
        let still_there: usize = held.iter().map(|byte| usize::from(*byte)).sum();
        assert_eq!(still_there, HELD);
    }

    #[test]
    fn memory_is_released_for_a_window_that_stayed_as_it_was_and_not_for_one_that_moved() {
        let stayed = Arc::new(AtomicU64::new(3));
        let moved = Arc::new(AtomicU64::new(3));

        let released = release_after(Duration::from_millis(1), stayed);
        let left_alone = release_after(Duration::from_millis(200), Arc::clone(&moved));
        release_once_settled(Arc::clone(&moved));
        moved.fetch_add(1, Ordering::Relaxed);

        let said =
            [released, left_alone].map(|waiting| waiting.and_then(|thread| thread.join().ok()));
        assert_eq!(said, [Some(true), Some(false)]);
    }
}
