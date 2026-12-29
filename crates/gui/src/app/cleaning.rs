//! The clean run of the window: the question before it, its worker, and the log after it.

use std::mem;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use desilt_core::journal::Journal;
use desilt_core::scan::Chosen;
use eframe::egui;

use super::{App, Dialog, State};
use crate::clean::{self, Progress, Report};
use crate::confirm::Confirm;
use crate::job::Job;

impl App {
    /// Opens the dialog that asks before a clean run.
    pub(super) fn ask(&mut self) {
        if let State::Done(found) = &self.state {
            self.dialog = Some(Dialog::Confirm(
                Confirm::new(found.plan()).prepare(self.settings.preferences.quarantine),
            ));
        }
    }

    /// Starts the journal first. When that cannot be done nothing is deleted and the dialog says why.
    pub(super) fn start_clean(&mut self, mut confirm: Confirm, context: egui::Context) {
        let directory = self
            .journals
            .clone()
            .map_err(|reason| crate::locale::tr(&reason).to_owned());
        let journal = directory.and_then(|directory| {
            let vault = if self.settings.preferences.quarantine {
                let home = self
                    .kept
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .ok_or(crate::locale::tr("No local folder for Desilt Trash"))?;
                Some(desilt_core::quarantine::Vault::open(home).map_err(|error| {
                    crate::locale::message("Desilt Trash unavailable · {}", &[&error])
                })?)
            } else {
                None
            };
            let created = Journal::for_cleaning(&directory, SystemTime::now(), vault);
            created.map_err(|error| crate::locale::diagnostics::journal(&error))
        });
        match journal {
            Err(why) => {
                confirm.refuse(why);
                self.dialog = Some(Dialog::Confirm(confirm));
            }
            Ok(journal) => {
                let plan = confirm.plan();
                let (places, listed) = (plan.places.clone(), plan.listed.clone());
                let preferences = self.settings.preferences.clone();
                let (rules, environment) = (Arc::clone(&self.rules), self.environment.clone());
                self.clean(
                    context,
                    places.len(),
                    journal.path().to_owned(),
                    move |stop, progress| {
                        let rules = rules.expanded();
                        let scanner = super::configured(environment, rules, &preferences);
                        let chosen = places.iter().zip(&listed);
                        let chosen = chosen.filter_map(|(&place, listed)| {
                            Some((rules.get(place)?, Some(listed.as_ref())))
                        });
                        let chosen: Vec<Chosen<'_>> = chosen.collect();
                        clean::run(&scanner, &chosen, journal, stop, progress)
                    },
                );
            }
        }
    }

    /// What the window showed before is freed by the worker, as when a scan starts.
    fn clean(
        &mut self,
        context: egui::Context,
        rules: usize,
        journal: PathBuf,
        work: impl FnOnce(&AtomicBool, &Progress) -> Report + Send + 'static,
    ) {
        let shown_before = mem::replace(&mut self.state, State::Idle);
        let (progress, stop) = (
            Arc::new(Progress::new(self.settings.preferences.quarantine)),
            Arc::new(AtomicBool::new(false)),
        );
        crate::motion::begin(&context);
        let (told, asked) = (Arc::clone(&progress), Arc::clone(&stop));
        let job = Job::start(context, move || {
            drop(shown_before);
            work(&asked, &told)
        });
        self.state = State::Cleaning {
            job,
            progress,
            stop,
            journal,
            rules,
        };
    }

    /// Stops what runs and waits for a clean run to record what it deleted.
    pub fn end(&self) {
        self.stop();
        if let State::Cleaning { job, .. } = &self.state {
            job.wait();
        }
    }

    /// A window that sits in the tray hides there when asked to close. Any other stops a
    /// clean run that goes and closes once it is over.
    pub(super) fn answer_close(&mut self, context: &egui::Context) {
        let is_asked = context.input(|input| input.viewport().close_requested());
        if is_asked && self.stays_in_tray() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.set_hidden(true, context);
            return;
        }
        let is_cleaning = matches!(self.state, State::Cleaning { .. });
        if is_cleaning && is_asked {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.stop();
            self.closes_when_cleaned = true;
        }
        if !is_cleaning && mem::take(&mut self.closes_when_cleaned) {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(super) fn open_log(&mut self) {
        if let (State::Cleaned(report), Some(opener)) = (&self.state, self.opener) {
            self.open_error = clean::open_error(Some(opener), &report.journal);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{self, Write};
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use desilt_core::environment::Environment;
    use desilt_core::winapp2;
    #[cfg(windows)]
    use desilt_core::{builtin, machine};
    use eframe::egui::accesskit::Role;
    use eframe::egui::{Event, Key, Modifiers, ViewportCommand, ViewportEvent, ViewportId};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use rstest::rstest;
    use tempfile::TempDir;

    use super::super::tests::{is_done, progress, two_files, window};
    use super::*;
    use crate::clean::{Step, Trouble};
    use crate::settings::{self, Settings};
    use crate::testing::{asked, run_until};
    use crate::tray::{self, Wake};

    fn report(app: &App) -> Option<&Report> {
        match &app.state {
            State::Cleaned(report) => Some(report),
            _ => None,
        }
    }

    fn is_cleaned(app: &App) -> bool {
        report(app).is_some()
    }

    fn is_at_a_rule(app: &App) -> bool {
        matches!(&app.state, State::Cleaning { progress, .. } if progress.step().rule == 1)
    }

    /// The window after a scan of two junk files and a cookie, with a folder for its logs.
    fn scanned(logs: &Path) -> (TempDir, Harness<'static, App>) {
        let (directory, rules) = two_files();
        let app = App::new(rules, Environment::default(), None);
        let mut harness = window(app.with_journals(Ok(logs.to_owned()), "attrib"));
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);
        (directory, harness)
    }

    fn left(directory: &TempDir) -> Vec<String> {
        let mut left = Vec::new();
        for folder in ["Cache", "Cookies"] {
            let files = fs::read_dir(directory.path().join(folder)).unwrap();
            left.extend(files.map(|file| file.unwrap().file_name().into_string().unwrap()));
        }
        left.sort();
        left
    }

    fn logs_in(folder: &Path) -> Vec<PathBuf> {
        let logs = fs::read_dir(folder).unwrap();
        logs.map(|log| log.unwrap().path()).collect()
    }

    #[test]
    fn clean_and_open_log_before_a_scan_leave_the_window_idle() {
        let mut app = App::new(Vec::new(), Environment::default(), None);

        app.ask();
        app.open_log();

        assert!(app.dialog.is_none());
        assert!(matches!(app.state, State::Idle));
    }

    #[test]
    fn ticked_files_are_deleted_after_the_question_and_the_log_lists_them() {
        let logs = TempDir::new().unwrap();
        let (directory, mut harness) = scanned(logs.path());

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label("Permanently delete 2 files?");
        let before = (left(&directory), logs_in(logs.path()));
        harness.get_by_label("Delete 2 files").click();
        run_until(&mut harness, is_cleaned);

        let written = logs_in(logs.path());
        assert_eq!(
            before,
            (
                vec![
                    "a-small.tmp".to_owned(),
                    "b-large.tmp".to_owned(),
                    "c.db".to_owned()
                ],
                Vec::new()
            )
        );
        assert_eq!(
            (left(&directory), written.len()),
            (vec!["c.db".to_owned()], 1)
        );
        harness.get_by_label("Deleted 2 files, 2.0 KiB");
        let log = format!("Log: {}", written[0].display());
        assert!(harness.query_by_label(&log).is_none());
        harness.get_by_label("Open log").hover();
        harness.run_steps(40);
        harness.get_by_label(&log);
        let listed = fs::read_to_string(&written[0]).unwrap();
        assert!(
            listed.contains("[Program Caches]\n") && listed.contains("= files: 2, bytes: 2058\n")
        );
        assert!(!listed.contains("Cookies"), "{listed}");
        assert!(harness.query_by_label("Cancel").is_none());
        harness.get_by_label("Open log").click();
        harness.run();
        harness.get_by_label("Deleted 2 files, 2.0 KiB");
        harness.get_by_label("Scan again").click();
        run_until(&mut harness, is_done);
        harness.get_by_label("0 B selected");
    }

    #[test]
    fn cancel_and_escape_close_the_question_and_nothing_is_deleted() {
        let logs = TempDir::new().unwrap();
        let (directory, mut harness) = scanned(logs.path());

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
        let after_cancel = harness
            .query_by_label("Permanently delete 2 files?")
            .is_none();
        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        let is_asked_again = harness
            .query_by_label("Permanently delete 2 files?")
            .is_some();
        harness.key_press(Key::Escape);
        harness.run();

        assert!(after_cancel && is_asked_again);
        assert!(
            harness
                .query_by_label("Permanently delete 2 files?")
                .is_none()
        );
        assert_eq!(left(&directory).len(), 3);
        assert_eq!(logs_in(logs.path()), Vec::<PathBuf>::new());
        assert!(matches!(harness.state().state, State::Done(_)));
    }

    #[test]
    fn what_is_behind_the_question_hears_no_key() {
        let logs = TempDir::new().unwrap();
        let (directory, mut harness) = scanned(logs.path());
        let (cookies, as_scanned) = ("Program Cookies", "2 files in 1 rule ·");

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::CheckBox, cookies)
            .focus();
        harness.key_press(Key::Space);
        harness.step();
        harness.run();

        assert!(harness.query_by_label_contains(as_scanned).is_some());
        assert!(matches!(harness.state().state, State::Done(_)));
        assert_eq!(left(&directory).len(), 3);
        assert_eq!(logs_in(logs.path()), Vec::<PathBuf>::new());
    }

    #[test]
    fn personal_rule_is_cleaned_only_with_the_consent_of_the_dialog() {
        let logs = TempDir::new().unwrap();
        let (directory, mut harness) = scanned(logs.path());
        let cookies = "Program Cookies";

        harness
            .get_by_role_and_label(Role::CheckBox, cookies)
            .click();
        harness.run();
        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label("Permanently delete 3 files?");
        harness.get_by_label("Delete 3 files").click();
        harness.run_steps(3);
        let without_consent = (left(&directory).len(), is_cleaned(harness.state()));
        let consent = "Also delete personal data";
        harness
            .get_by_role_and_label(Role::CheckBox, consent)
            .click();
        harness.run();
        harness.get_by_label("Delete 3 files").click();
        run_until(&mut harness, is_cleaned);

        assert_eq!(without_consent, (3, false));
        assert_eq!(left(&directory), Vec::<String>::new());
        harness.get_by_label("Deleted 3 files, 2.0 KiB");
    }

    #[cfg(windows)]
    #[test]
    fn recycle_bin_of_a_removed_account_is_found_and_emptied_through_the_window() {
        let (logs, drive) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let folder = drive.path().join(r"$Recycle.Bin\S-1-5-21-7-8-9-500");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("$RA1B2C3.txt"), vec![b'x'; 2048]).unwrap();
        fs::write(folder.join("desktop.ini"), "kept").unwrap();
        let drives = [drive.path().to_str().unwrap()];
        let environment = Environment::default().with("FixedDrive", drives);
        let environment = environment.with("UserSid", [machine::account().unwrap()]);
        let app = App::new(builtin::rules(), environment, None);
        let mut harness = window(app.with_journals(Ok(logs.path().to_owned()), "attrib"));
        let rule = "Recycle Bin of Removed Accounts";

        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);
        harness.get_by_role_and_label(Role::CheckBox, rule).click();
        harness.run();
        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::CheckBox, "Also delete personal data")
            .click();
        harness.run();
        harness.get_by_label("Delete 1 file").click();
        run_until(&mut harness, is_cleaned);

        let names = fs::read_dir(&folder).unwrap();
        let names: Vec<_> = names.map(|file| file.unwrap().file_name()).collect();
        assert_eq!(names, ["desktop.ini"]);
        harness.get_by_label("Deleted 1 file, 2.0 KiB");
    }

    #[test]
    fn clean_run_that_cannot_be_logged_does_not_start_and_the_dialog_says_why() {
        let blocked = TempDir::new().unwrap();
        let not_a_folder = blocked.path().join("taken");
        fs::write(&not_a_folder, "a file where the folder would be").unwrap();
        let (directory, mut harness) = scanned(&not_a_folder);

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label("Delete 2 files").click();
        let refusal = "Nothing was deleted: cannot create the journal `";
        let deadline = Instant::now() + Duration::from_secs(10);
        while harness.query_by_label_contains(refusal).is_none() && Instant::now() < deadline {
            harness.step();
        }
        harness.get_by_label_contains(refusal);
        harness.get_by_label("Cancel");
        assert_eq!(left(&directory).len(), 3);
        assert!(matches!(harness.state().state, State::Done(_)));
    }

    #[test]
    fn window_without_a_folder_for_logs_cleans_nothing() {
        let (directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label("Delete 2 files").click();
        harness.run();

        harness.get_by_label("Nothing was deleted: no folder was named for the log");
        assert_eq!(left(&directory).len(), 3);
    }

    struct PausedLog {
        file: fs::File,
        reached: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
    }

    impl Write for PausedLog {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.file.write_all(bytes)?;
            if String::from_utf8_lossy(bytes).contains("+ batch 2:") {
                self.reached.send(()).unwrap();
                self.resume.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    #[rstest]
    #[case::finish(false)]
    #[case::stop(true)]
    fn the_window_counts_files_between_batches_of_one_rule(#[case] stop_at_half: bool) {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        let first = root.join("a.tmp");
        let second = root.join("b.tmp");
        fs::write(&first, "one").unwrap();
        fs::write(&second, "second").unwrap();
        let text = format!(
            "[Two]\nDetectFile={0}\nFileKey1={0}|a.tmp\nFileKey2={0}|b.tmp\n",
            root.display()
        );
        let rules = winapp2::parse(&text).rules;
        let scanner = super::super::scanner(Environment::default(), &rules).identifying();
        let listed = scanner.scan(&rules[0]);
        let mut harness = window(App::new(rules.clone(), Environment::default(), None));
        let path = root.join("log.txt");
        let (reached, paused) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let writer = PausedLog {
            file: fs::File::create_new(&path).unwrap(),
            reached,
            resume,
        };
        let log = Journal::start(writer, path.clone(), SystemTime::now()).unwrap();
        let context = harness.ctx.clone();
        harness
            .state_mut()
            .clean(context, 1, path, move |stop, progress| {
                clean::run(&scanner, &[(&rules[0], Some(&listed))], log, stop, progress)
            });

        paused.recv_timeout(Duration::from_secs(10)).unwrap();
        harness.run_steps(2);
        assert!(!first.exists() && second.exists());
        assert_eq!(progress(&harness), Some(50.0));
        harness.get_by_label("3 B");
        harness.get_by_label("1");
        if stop_at_half {
            harness.get_by_label("Stop").click();
            harness.step();
        }
        release.send(()).unwrap();
        run_until(&mut harness, is_cleaned);
        let report = report(harness.state()).unwrap();
        let expected = if stop_at_half { (1, 3) } else { (2, 9) };
        assert_eq!((report.done.files, report.done.bytes), expected);
        assert_eq!(report.was_stopped, stop_at_half);
        assert_eq!(second.exists(), stop_at_half);
    }

    #[test]
    fn screen_of_a_clean_run_counts_what_went_and_names_the_rule_it_is_at() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (release, released) = mpsc::channel::<()>();
        let journal = PathBuf::from(r"C:\logs\clean.txt");

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 3, journal.clone(), move |_, progress| {
                progress.note("Program Caches", 1104, 2 * 1024 * 1024);
                released.recv().unwrap();
                Report {
                    done: progress.step(),
                    journal: PathBuf::from(r"C:\logs\clean.txt"),
                    was_stopped: false,
                    trouble: Some(Trouble::Log),
                }
            });
        let has_begun = |app: &App| report(app).is_none() && is_at_a_rule(app);
        run_until(&mut harness, has_begun);

        harness.get_by_label("Deleting files");
        for text in ["1,104", "files deleted", "2.0 MiB", "size of deleted files"] {
            harness.get_by_label(text);
        }
        harness.get_by_label("Rule 1 of 3 · Program Caches");
        assert_eq!(progress(&harness), Some(0.0));
        assert_eq!(harness.query_all_by_role(Role::Button).count(), 5);
        harness.get_by_label("Stop");
        release.send(()).unwrap();
        run_until(&mut harness, is_cleaned);
        harness.get_by_label("Deleted 1,104 files, 2.0 MiB");
        harness.get_by_label(
            "A log write error stopped cleaning and may have left the last entries incomplete",
        );
        harness.get_by_label("Open log").focus();
        harness.run();
        harness.get_by_label(r"Log: C:\logs\clean.txt");
    }

    #[test]
    fn folder_errors_warn_without_claiming_to_know_the_number_of_files() {
        let mut app = App::new(Vec::new(), Environment::default(), None);
        app.state = State::Cleaned(Report {
            done: Step {
                unreadable: 1,
                unpruned: 2,
                ..Step::default()
            },
            journal: PathBuf::from(r"C:\logs\clean.txt"),
            was_stopped: false,
            trouble: None,
        });
        let mut harness = window(app);
        harness.run();
        harness.get_by_label_contains(
            "Cleaning incomplete · 1 folder read error, 2 folder removal errors",
        );
        harness.get_by_label("Open log");
        assert!(
            harness
                .query_by_label_contains("file could not be deleted")
                .is_none()
        );
    }

    #[test]
    fn clean_run_whose_worker_dies_tells_what_it_had_deleted_by_then() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let journal = PathBuf::from(r"C:\logs\clean.txt");

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 2, journal, |_, progress| {
                progress.note("Program Caches", 1, 5);
                panic!("the worker of this test dies on purpose");
            });
        run_until(&mut harness, is_cleaned);

        let report = report(harness.state()).unwrap();
        assert_eq!(report.trouble, Some(Trouble::Died));
        let noted = harness.state().settings.last_clean.unwrap();
        assert_eq!(noted.bytes, 5);
        let done = Step {
            rule: 1,
            name: "Program Caches".to_owned(),
            files: 1,
            bytes: 5,
            kept: 1,
            ..Step::default()
        };
        assert_eq!(report.done, done);
        harness.get_by_label("Deleted 1 file, 5 B");
        harness.get_by_label("1 file could not be deleted and was kept");
        harness.get_by_label(
            "Cleaning stopped unexpectedly, so the totals and log may omit the last rule",
        );
    }

    #[test]
    fn window_that_closes_waits_for_the_rule_being_cleaned_and_starts_no_other() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (begun, has_begun) = mpsc::channel::<()>();

        let context = egui::Context::default();
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        harness
            .state_mut()
            .clean(context, 2, journal.clone(), move |stop, progress| {
                begun.send(()).unwrap();
                let is_stopped = || stop.load(Ordering::Relaxed);
                let waited = std::iter::repeat_with(std::thread::yield_now);
                waited.take_while(|()| !is_stopped()).count();
                std::thread::sleep(std::time::Duration::from_millis(150));
                progress.note("Program Caches", 2, 7);
                Report {
                    done: progress.step(),
                    journal,
                    was_stopped: true,
                    trouble: None,
                }
            });
        has_begun.recv().unwrap();
        harness.state().end();
        harness.state().end();
        harness.step();

        let report = report(harness.state()).unwrap();
        assert_eq!((report.done.files, report.done.bytes), (2, 7));
        assert_eq!(report.trouble, None);
    }

    #[test]
    fn file_that_came_after_the_scan_is_left_and_the_result_and_the_log_say_so() {
        let logs = TempDir::new().unwrap();
        let (directory, mut harness) = scanned(logs.path());
        fs::write(directory.path().join("Cache").join("new.tmp"), "junk").unwrap();

        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        harness.get_by_label(
            "Desilt deletes only files from this scan and folders left empty where rules allow, \
             skipping new, replaced or resized files",
        );
        harness.get_by_label("Delete 2 files").click();
        run_until(&mut harness, is_cleaned);

        assert_eq!(left(&directory), ["c.db", "new.tmp"]);
        harness.get_by_label("Deleted 2 files, 2.0 KiB");
        harness.get_by_label(
            "Scan again to check for new or changed files and those no longer eligible for cleaning",
        );
        let listed = fs::read_to_string(&logs_in(logs.path())[0]).unwrap();
        assert!(
            listed.contains("! matches skipped against the scan: 1\n"),
            "{listed}"
        );
    }

    #[test]
    fn stop_on_the_cleaning_screen_ends_the_run_and_the_result_says_it_was_stopped() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (release, released) = mpsc::channel::<()>();
        let journal = PathBuf::from(r"C:\logs\clean.txt");

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 2, journal.clone(), move |stop, progress| {
                progress.note("Program Caches", 2, 7);
                released.recv().unwrap();
                let done = Step {
                    unlisted: 3,
                    ..progress.step()
                };
                Report {
                    done,
                    journal,
                    was_stopped: stop.load(Ordering::Relaxed),
                    trouble: None,
                }
            });
        run_until(&mut harness, is_at_a_rule);
        let running = harness.query_by_label("Deleting files").is_some();
        let bar_while_running = progress(&harness).is_some();
        harness.get_by_label("Stop").click();
        harness.run_steps(2);
        let is_stopping = harness.query_by_label("Stopping").is_some();
        let stop_is_off = harness.get_by_label("Stop").accesskit_node().is_disabled();
        let is_told = harness.query_by_label("Saving the cleaning log");
        let is_told = is_told.is_some();
        let bar_while_stopping = progress(&harness).is_some();
        let turns_while_stopping = harness.ctx.has_requested_repaint();
        release.send(()).unwrap();
        run_until(&mut harness, is_cleaned);

        assert!(running && is_stopping && stop_is_off && is_told);
        assert_eq!((bar_while_running, bar_while_stopping), (true, false));
        assert!(turns_while_stopping);
        harness.get_by_label("Stopped · Deleted 2 files, 7 B");
        harness.get_by_label("Unprocessed files were left in place");
        harness.get_by_label(
            "Scan again to check for new or changed files and those no longer eligible for cleaning",
        );
    }

    #[test]
    fn keys_start_nothing_while_a_clean_run_goes_and_escape_stops_it() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (release, released) = mpsc::channel::<()>();
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        let is_asked_to_stop = |app: &App| matches!(&app.state, State::Cleaning { stop, .. } if stop.load(Ordering::Relaxed));
        let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
        let quit = Event::Key {
            key: Key::Q,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl,
        };

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 2, journal.clone(), move |stop, progress| {
                progress.note("Program Caches", 2, 7);
                released.recv().unwrap();
                Report {
                    done: progress.step(),
                    journal,
                    was_stopped: stop.load(Ordering::Relaxed),
                    trouble: None,
                }
            });
        run_until(&mut harness, is_at_a_rule);
        harness.key_press(Key::F5);
        harness.key_press(Key::Delete);
        harness.key_press_modifiers(ctrl, Key::A);
        harness.step();
        let is_going = is_at_a_rule(harness.state()) && !is_asked_to_stop(harness.state());
        let asks_nothing = harness.state().dialog.is_none();
        harness.input_mut().events.push(quit);
        harness.step();
        let by_ctrl_q = asked(&harness);
        harness.key_press(Key::Escape);
        harness.step();
        let after_escape = is_asked_to_stop(harness.state());
        release.send(()).unwrap();
        run_until(&mut harness, is_cleaned);
        let was_stopped = report(harness.state()).map(|report| report.was_stopped);

        assert!(is_going && asks_nothing && after_escape);
        assert_eq!(by_ctrl_q, [ViewportCommand::Close]);
        assert_eq!(was_stopped, Some(true));
    }

    #[test]
    fn window_in_the_tray_hides_while_it_cleans_and_quit_waits_for_the_run() {
        let (_directory, rules) = two_files();
        let in_tray = Settings {
            tray: true,
            ..Settings::default()
        };
        let app = App::new(rules, Environment::default(), None);
        let app = app.with_settings(in_tray, None, settings::utc);
        let (put, rest) = (tray::testing::put, tray::testing::rest);
        let mut harness = window(app.with_tray(Some(put), rest, &egui::Context::default()));
        let (release, released) = mpsc::channel::<()>();
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        let ask_to_close = |harness: &mut Harness<'_, App>| {
            let viewport = harness.input_mut().viewports.get_mut(&ViewportId::ROOT);
            viewport.unwrap().events.push(ViewportEvent::Close);
            harness.step();
            asked(harness)
        };
        let is_asked_to_stop = |app: &App| matches!(&app.state, State::Cleaning { stop, .. } if stop.load(Ordering::Relaxed));

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 2, journal.clone(), move |stop, progress| {
                progress.note("Program Caches", 2, 7);
                released.recv().unwrap();
                Report {
                    done: progress.step(),
                    journal,
                    was_stopped: stop.load(Ordering::Relaxed),
                    trouble: None,
                }
            });
        run_until(&mut harness, is_at_a_rule);
        let hidden = ask_to_close(&mut harness);
        let goes_on = is_at_a_rule(harness.state()) && !is_asked_to_stop(harness.state());
        let said = tray::testing::heard();
        let rested_while_cleaning = tray::testing::rested();
        tray::testing::wake(Wake::Quit);
        harness.step();
        let quit = asked(&harness);
        let waits = ask_to_close(&mut harness);
        let is_stopping = is_asked_to_stop(harness.state());
        release.send(()).unwrap();
        harness.state().end();
        harness.step();
        let when_over = asked(&harness);

        let to_the_tray = [
            ViewportCommand::CancelClose,
            ViewportCommand::Visible(false),
        ];
        assert_eq!(hidden, to_the_tray);
        assert!(goes_on && is_stopping);
        assert_eq!(rested_while_cleaning, [0_u64; 0], "a run keeps its memory");
        assert_eq!(
            said.last().map(String::as_str),
            Some("says Desilt: cleaning")
        );
        assert_eq!(quit, [ViewportCommand::Close]);
        assert_eq!(waits, [ViewportCommand::CancelClose]);
        assert_eq!(when_over, [ViewportCommand::Close]);
    }

    #[test]
    fn minimized_window_asked_to_close_while_it_cleans_closes_once_the_run_is_recorded() {
        let (_directory, rules) = two_files();
        let folder = TempDir::new().unwrap();
        let kept = folder.path().join("settings.txt");
        let app = App::new(rules, Environment::default(), None);
        let mut app = app.with_settings(Settings::default(), Some(kept.clone()), settings::utc);
        let (release, released) = mpsc::channel::<()>();
        let (begun, has_begun) = mpsc::channel();
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        let context = egui::Context::default();
        // What eframe gives a minimized window: no frame, only a tick with the state of the window.
        let tick = |app: &mut App, is_asked_to_close: bool| {
            let mut input = egui::RawInput::default();
            let window = input.viewports.entry(ViewportId::ROOT).or_default();
            window.minimized = Some(true);
            window
                .events
                .extend(is_asked_to_close.then_some(ViewportEvent::Close));
            let asked = context.run_logic(&input, |context| app.tick(context));
            let of_the_window = asked.viewport_commands.get(&ViewportId::ROOT);
            of_the_window.cloned().unwrap_or_default()
        };

        app.clean(
            context.clone(),
            2,
            journal.clone(),
            move |stop, progress| {
                progress.note("Program Caches", 2, 7);
                begun.send(()).unwrap();
                released.recv().unwrap();
                Report {
                    done: progress.step(),
                    journal,
                    was_stopped: stop.load(Ordering::Relaxed),
                    trouble: None,
                }
            },
        );
        has_begun.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(is_at_a_rule(&app));
        let asked = tick(&mut app, true);
        let is_stopping =
            matches!(&app.state, State::Cleaning { stop, .. } if stop.load(Ordering::Relaxed));
        let while_it_records = tick(&mut app, false);
        let nothing_kept_yet = !kept.exists();
        release.send(()).unwrap();
        app.end();
        let when_over = tick(&mut app, false);

        assert_eq!(asked, [ViewportCommand::CancelClose]);
        assert!(is_stopping && nothing_kept_yet);
        assert_eq!(while_it_records, []);
        assert_eq!(when_over, [ViewportCommand::Close]);
        assert_eq!(report(&app).map(|report| report.was_stopped), Some(true));
        let written = fs::read_to_string(&kept).unwrap();
        assert!(written.contains("last_clean="), "{written}");
    }

    #[test]
    fn window_asked_to_close_while_cleaning_stays_until_the_run_is_over_then_closes() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (release, released) = mpsc::channel::<()>();
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        let ask_to_close = |harness: &mut Harness<'_, App>| {
            let viewport = harness.input_mut().viewports.get_mut(&ViewportId::ROOT);
            viewport.unwrap().events.push(ViewportEvent::Close);
            harness.step();
            asked(harness)
        };

        let context = egui::Context::default();
        harness
            .state_mut()
            .clean(context, 2, journal.clone(), move |stop, progress| {
                progress.note("Program Caches", 2, 7);
                released.recv().unwrap();
                Report {
                    done: progress.step(),
                    journal,
                    was_stopped: stop.load(Ordering::Relaxed),
                    trouble: None,
                }
            });
        run_until(&mut harness, is_at_a_rule);
        let first = ask_to_close(&mut harness);
        let second = ask_to_close(&mut harness);
        harness.run_steps(2);
        let closing = "Saving the cleaning log before closing";
        let is_told = harness.query_by_label(closing).is_some();
        release.send(()).unwrap();
        harness.state().end();
        harness.step();
        let when_over = asked(&harness);
        let was_stopped = report(harness.state()).map(|report| report.was_stopped);
        let later = ask_to_close(&mut harness);

        assert_eq!(first, [ViewportCommand::CancelClose]);
        assert_eq!(second, [ViewportCommand::CancelClose]);
        assert!(is_told);
        assert_eq!(when_over, [ViewportCommand::Close]);
        assert_eq!(was_stopped, Some(true));
        assert_eq!(later, []);
    }
}
