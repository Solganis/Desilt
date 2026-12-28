//! The window driving itself to be measured: scan, open the largest rule, jump through its table.

use std::num::NonZeroU16;
use std::time::Instant;

use eframe::egui;

use crate::files::Chosen;
use crate::rules::Found;

#[derive(Debug)]
pub struct Smoke {
    main_started: Instant,
    frames: NonZeroU16,
    first_frame_ms: Option<u128>,
    scan_started: Instant,
    scan_ms: Option<u128>,
    /// From the frame that saw the scan end to the frame that saw the files largest first.
    order_ms: Option<u128>,
    jumps: u32,
    frame_seconds: Vec<f32>,
    row: usize,
}

impl Smoke {
    pub fn new(main_started: Instant, frames: NonZeroU16) -> Self {
        Self {
            main_started,
            frames,
            first_frame_ms: None,
            scan_started: main_started,
            scan_ms: None,
            order_ms: None,
            jumps: 0,
            frame_seconds: Vec::new(),
            row: 0,
        }
    }

    /// The row the table of files is told to show at its top.
    pub fn row(&self) -> usize {
        self.row
    }

    /// A frame that brings no time for the one before does not hold the run up.
    pub fn is_over(&self) -> bool {
        self.jumps > u32::from(self.frames.get())
    }

    pub fn frame_begins(&mut self) {
        let since_main = self.main_started.elapsed().as_millis();
        self.first_frame_ms.get_or_insert(since_main);
    }

    pub fn scan_begins(&mut self) {
        self.scan_started = Instant::now();
    }

    /// One frame of a window that has its results. While the files are put in order it only waits.
    pub fn step(&mut self, found: &mut Found, context: &egui::Context, frame_seconds: Option<f32>) {
        let since_scan_began = self.scan_started.elapsed().as_millis();
        let Some(scan_ms) = self.scan_ms else {
            self.scan_ms = Some(since_scan_began);
            return found.choose_the_one_with_most_files(context);
        };
        let is_settled = !found.chosen().is_some_and(Chosen::is_sorting);
        let is_ordered = found.chosen().is_some_and(Chosen::is_largest_first);
        let ordered_ms = is_ordered.then_some(since_scan_began - scan_ms);
        self.order_ms = self.order_ms.or(ordered_ms);
        let frames = self.frames.get();
        let was_a_jump = is_settled && self.jumps > 0 && self.jumps <= u32::from(frames);
        self.frame_seconds
            .extend(frame_seconds.filter(|_| was_a_jump));
        self.jumps = self.jumps.saturating_add(u32::from(is_settled));
        let rows = found.chosen().map_or(0, Chosen::rows);
        let jumps_made = u16::try_from(self.jumps).unwrap_or(frames).min(frames);
        let row = rows * usize::from(jumps_made) / usize::from(frames);
        self.row = row.min(rows.saturating_sub(1));
    }

    pub fn report(&self, found: &Found) -> String {
        let frames = self.frames.get();
        let timed = u16::try_from(self.frame_seconds.len()).unwrap_or(u16::MAX);
        let slowest = self.frame_seconds.iter().copied().fold(0.0, f32::max);
        let total = self
            .frame_seconds
            .iter()
            .fold(0.0, |total, seconds| total + seconds);
        let mean = total / f32::from(timed.max(1));
        let ordered = match self.order_ms {
            Some(order_ms) => {
                format!("had the files of the largest rule in order {order_ms} ms later")
            }
            None => "put no rule in order".to_owned(),
        };
        format!(
            "the window first drew {} ms after main started\n\
             scan took {} ms, {} rules, {} files\n\
             the window {ordered}\n\
             jumped through {} rows from top to bottom in {frames} frames, {timed} of them timed: \
             processor time mean {:.2} ms, slowest {:.2} ms",
            self.first_frame_ms.unwrap_or_default(),
            self.scan_ms.unwrap_or_default(),
            found.rules(),
            found.files(),
            found.chosen().map_or(0, Chosen::rows),
            mean * 1000.0,
            slowest * 1000.0,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    use desilt_core::rule::Rule;
    use desilt_core::scan::{FoundDirectory, RuleScan};

    use super::*;
    use crate::rules::Scanned;

    fn hundred_files() -> Found {
        let files = (1..=100_u64).map(|size| (format!("f{size:03}.tmp"), size));
        let directory = FoundDirectory::new(Path::new(r"C:\Cache"), files).unwrap();
        let scan = RuleScan::new(vec![directory], Vec::new());
        Found::new(vec![Scanned::of(0, &Rule::new("Caches"), scan)], &[])
    }

    fn smoke(frames: u16) -> Smoke {
        Smoke::new(Instant::now(), NonZeroU16::new(frames).unwrap())
    }

    /// Waits for the ordering to end, ten seconds at most.
    fn settle(found: &mut Found) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while found.chosen().is_some_and(Chosen::is_sorting) && Instant::now() < deadline {
            thread::yield_now();
            found.poll();
        }
    }

    #[test]
    fn jumps_wait_until_the_files_are_in_order() {
        let (mut found, context, mut smoke) = (hundred_files(), egui::Context::default(), smoke(4));

        smoke.step(&mut found, &context, None);
        let release = found.choose_and_hold(0, egui::Context::default());
        for _ in 0..5 {
            smoke.step(&mut found, &context, Some(0.002));
        }
        let while_sorting = (
            smoke.jumps,
            smoke.row,
            smoke.order_ms,
            smoke.frame_seconds.len(),
        );
        drop(release);
        settle(&mut found);
        for _ in 0..3 {
            smoke.step(&mut found, &context, Some(0.002));
        }

        assert_eq!(while_sorting, (0, 0, None, 0));
        assert_eq!((smoke.jumps, smoke.row), (3, 75));
        assert_eq!((smoke.frame_seconds.len(), smoke.is_over()), (2, false));
        assert!(smoke.order_ms.is_some());
    }

    #[test]
    fn run_ends_when_the_jumps_are_made_also_when_a_frame_brings_no_time() {
        let (mut found, context, mut smoke) = (hundred_files(), egui::Context::default(), smoke(4));
        smoke.step(&mut found, &context, None);
        settle(&mut found);

        for seconds in [None, Some(0.001), None, Some(0.003)] {
            smoke.step(&mut found, &context, seconds);
        }
        let before_the_last = smoke.is_over();
        smoke.step(&mut found, &context, Some(0.002));

        assert!(!before_the_last && smoke.is_over());
        let report = smoke.report(&found);
        let last = report.lines().last().unwrap();
        assert_eq!(
            last,
            "jumped through 100 rows from top to bottom in 4 frames, 3 of them timed: \
             processor time mean 2.00 ms, slowest 3.00 ms"
        );
        assert!(report.contains("\nthe window had the files of the largest rule in order "));
    }

    #[test]
    fn run_of_the_most_frames_that_can_be_asked_for_ends() {
        let (mut found, context) = (hundred_files(), egui::Context::default());
        let mut smoke = smoke(u16::MAX);
        smoke.step(&mut found, &context, None);
        settle(&mut found);

        let mut steps = 0..70_000;
        let ended_after = steps.find(|_| {
            smoke.step(&mut found, &context, Some(0.001));
            smoke.is_over()
        });

        assert_eq!(ended_after, Some(65_535));
        assert_eq!((smoke.frame_seconds.len(), smoke.row), (65_535, 99));
    }

    #[test]
    fn report_says_so_when_no_rule_was_put_in_order() {
        let (mut none, context) = (Found::new(Vec::new(), &[]), egui::Context::default());
        let mut died = hundred_files();
        let (mut of_none, mut of_died) = (smoke(1), smoke(1));

        of_died.step(&mut died, &context, None);
        died.choose_and_die(0);
        settle(&mut died);
        for _ in 0..3 {
            of_none.step(&mut none, &context, None);
            of_died.step(&mut died, &context, None);
        }

        for (smoke, found) in [(of_none, none), (of_died, died)] {
            let report = smoke.report(&found);
            assert!(smoke.is_over());
            assert!(
                report.contains("\nthe window put no rule in order\n"),
                "{report}"
            );
            let timed = "0 of them timed: processor time mean 0.00 ms, slowest 0.00 ms";
            assert!(report.ends_with(timed), "{report}");
        }
    }
}
