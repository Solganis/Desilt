//! One window of the program for a folder of data: a second start shows the first and ends.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, Listener, ListenerOptions, Name, Stream};

use crate::tray::{Relay, Wake};

/// How long a later start waits for the first to answer. A first that was started a moment ago
/// answers only once its window is made.
const PATIENCE: Duration = Duration::from_secs(5);
/// What the first answers with once it has asked its window to show.
const TAKEN: u8 = 1;
/// After a connection that failed the first waits this long, so that a fault that stays cannot spin.
const PAUSE: Duration = Duration::from_millis(50);

/// The first start over a folder of data, with what later starts reach it by, unless the system
/// gave nothing of the kind.
pub struct First(Option<Listener>);

/// What came of asking the start that listens on a name to show its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Answered,
    /// Something listens and did not answer in time, or not as a first does.
    Unanswered,
    /// The listener closed the connection before sending an answer.
    Closed,
    Nobody,
}

/// Linux can have distinct profiles whose names differ only in case.
fn name(home: &Path) -> String {
    #[cfg(not(target_os = "linux"))]
    let folded = home.to_string_lossy().to_lowercase();
    #[cfg(target_os = "linux")]
    let folded = home.to_string_lossy();
    // FNV-1a, since the hasher of the standard library may change with a release of Rust.
    let hash = folded
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("desilt-{hash:016x}")
}

/// Nothing when another start over `home` has a window and answered that it shows it. A start
/// that gets no answer opens its own window rather than leave the user with none.
pub fn claim(home: Option<&Path>) -> Option<First> {
    match home {
        Some(home) => claim_as(&name(home), PATIENCE),
        None => Some(First(None)),
    }
}

fn claim_as(name: &str, patience: Duration) -> Option<First> {
    claim_socket(name.to_ns_name::<GenericNamespaced>(), patience)
}

fn claim_socket(socket: std::io::Result<Name<'_>>, patience: Duration) -> Option<First> {
    let Ok(name) = socket else {
        return Some(First(None));
    };
    // Twice: a start that lost the name to another in the same instant asks the one that won.
    for _attempt in 0..2 {
        match ask(&name, patience) {
            Asked::Answered => return None,
            Asked::Unanswered => return Some(First(None)),
            Asked::Closed | Asked::Nobody => {}
        }
        if let Ok(listener) = ListenerOptions::new().name(name.clone()).create_sync() {
            return Some(First(Some(listener)));
        }
    }
    Some(First(None))
}

/// Asks the start that listens on `name` to show its window.
fn ask(name: &Name<'_>, patience: Duration) -> Asked {
    let (told, tells) = mpsc::channel();
    let name = name.clone().into_owned();
    // On a thread of its own: a listener that lets nobody in would be waited for without end.
    thread::spawn(move || {
        let Ok(mut to_the_first) = Stream::connect(name) else {
            return told.send(Asked::Nobody);
        };
        let mut said = [0];
        let answer = match to_the_first.read_exact(&mut said) {
            Ok(()) if said == [TAKEN] => Asked::Answered,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe
                ) =>
            {
                Asked::Closed
            }
            _ => Asked::Unanswered,
        };
        // Windows retains the pipe name until the last connected handle is gone.
        drop(to_the_first);
        told.send(answer)
    });
    tells.recv_timeout(patience).unwrap_or(Asked::Unanswered)
}

impl First {
    /// Shows the window whenever a later start of the program asks, and answers that it did.
    pub fn serve(self, relay: Option<Relay>) {
        if let (Some(listener), Some(relay)) = (self.0, relay) {
            thread::spawn(move || {
                loop {
                    let asking = listener.accept();
                    if asking.is_ok() && !relay.pass(Wake::Show) {
                        // Release the name before the failed client sees EOF and retries.
                        drop(listener);
                        return;
                    }
                    let answered = asking.and_then(|mut asking| asking.write_all(&[TAKEN]));
                    thread::sleep([PAUSE, Duration::ZERO][usize::from(answered.is_ok())]);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process;
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    use eframe::egui::Context;

    use super::*;

    /// A name no other test and no other run of the tests has.
    fn own_name(of: &str) -> String {
        format!("desilt-test-{of}-{}", process::id())
    }

    fn listening(first: First) -> Receiver<Wake> {
        let (wakes, woken) = mpsc::channel();
        first.serve(Some(Relay::new(wakes, Context::default())));
        woken
    }

    fn has_a_way_in(start: Option<&First>) -> Option<bool> {
        start.map(|first| first.0.is_some())
    }

    #[test]
    fn second_start_asks_the_first_to_show_its_window_and_is_told_to_end() {
        let name = own_name("second");
        let first = claim_as(&name, PATIENCE);
        let at_first = has_a_way_in(first.as_ref());
        let woken = listening(first.unwrap());

        let later: Vec<bool> = (0..2)
            .map(|_| claim_as(&name, PATIENCE).is_none())
            .collect();

        let asked: Vec<Wake> = woken.try_iter().collect();
        assert_eq!(at_first, Some(true));
        assert_eq!(later, [true, true]);
        assert_eq!(
            asked,
            [Wake::Show, Wake::Show],
            "each was answered after its wake"
        );
    }

    #[test]
    fn an_unconfigured_window_does_not_keep_a_listener() {
        let name = own_name("unconfigured");
        let first = claim_as(&name, PATIENCE).unwrap();
        first.serve(None);
        assert_eq!(has_a_way_in(claim_as(&name, PATIENCE).as_ref()), Some(true));
    }

    #[test]
    fn the_second_start_replaces_a_closed_window_and_accepts_the_third_start() {
        let name = own_name("closed");
        let first = claim_as(&name, PATIENCE).unwrap();
        drop(listening(first));
        let second = claim_as(&name, PATIENCE);
        assert_eq!(has_a_way_in(second.as_ref()), Some(true));
        let woken = listening(second.unwrap());
        assert!(claim_as(&name, PATIENCE).is_none());
        assert_eq!(woken.try_iter().collect::<Vec<_>>(), [Wake::Show]);
    }

    #[test]
    fn start_that_left_before_it_was_answered_does_not_keep_later_ones_from_the_first() {
        let name = own_name("left");
        let first = claim_as(&name, PATIENCE).unwrap();
        let of_the_system = name.as_str().to_ns_name::<GenericNamespaced>().unwrap();

        let left = Stream::connect(of_the_system);
        let was_let_in = left.is_ok();
        drop(left);
        let woken = listening(first);
        let later = claim_as(&name, PATIENCE);

        assert!(was_let_in && later.is_none());
        assert_eq!(woken.try_iter().last(), Some(Wake::Show));
    }

    #[test]
    fn start_whose_name_the_system_refuses_is_a_first_that_nobody_reaches() {
        let refused = claim_socket(Err(std::io::ErrorKind::InvalidInput.into()), PATIENCE);
        assert_eq!(has_a_way_in(refused.as_ref()), Some(false));
        let unreadable = "desilt\0test";
        let too_long = format!("desilt-test-{}", "long".repeat(100));

        for unusable in [unreadable, &too_long] {
            let first = claim_as(unusable, PATIENCE);
            let at_first = has_a_way_in(first.as_ref());
            let woken = listening(first.unwrap());
            let second = claim_as(unusable, PATIENCE);

            assert_eq!(at_first, Some(false), "{unusable}");
            assert_eq!(has_a_way_in(second.as_ref()), Some(false), "{unusable}");
            assert!(woken.try_recv().is_err());
        }
    }

    #[test]
    fn start_that_gets_no_answer_opens_a_window_of_its_own_after_a_while() {
        let name = own_name("deaf");
        let deaf = claim_as(&name, PATIENCE);
        let short = Duration::from_millis(60);

        let asked_at = Instant::now();
        let let_in_and_not_answered = claim_as(&name, short);
        let waited = asked_at.elapsed();
        let asked_at = Instant::now();
        let not_let_in = claim_as(&name, short);
        let waited_outside = asked_at.elapsed();

        assert_eq!(has_a_way_in(deaf.as_ref()), Some(true));
        assert_eq!(has_a_way_in(let_in_and_not_answered.as_ref()), Some(false));
        assert_eq!(has_a_way_in(not_let_in.as_ref()), Some(false));
        for waited in [waited, waited_outside] {
            assert!(waited >= short && waited < PATIENCE, "{waited:?}");
        }
    }

    #[test]
    fn start_does_not_take_another_program_on_its_name_for_a_first() {
        let name = own_name("other");
        let of_the_system = name.as_str().to_ns_name::<GenericNamespaced>().unwrap();
        let other = ListenerOptions::new()
            .name(of_the_system)
            .create_sync()
            .unwrap();
        let (answered, reply) = mpsc::channel();
        let responder = thread::spawn(move || {
            let mut asking = other.accept().unwrap();
            asking.write_all(b"?").unwrap();
            answered.send(()).unwrap();
        });

        let start = claim_as(&name, PATIENCE);

        reply.recv_timeout(PATIENCE).unwrap();
        responder.join().unwrap();
        assert_eq!(has_a_way_in(start.as_ref()), Some(false));
    }

    #[test]
    fn profile_names_respect_the_platform_case_convention() {
        let here = name(Path::new(r"C:\Users\Anna\AppData\Local\desilt"));
        let cased = name(Path::new(r"c:\users\ANNA\appdata\local\Desilt"));
        let there = name(Path::new(r"C:\Users\Boris\AppData\Local\desilt"));

        assert_eq!(here == cased, !cfg!(target_os = "linux"));
        assert_ne!(here, there);
        assert_eq!(here.len(), "desilt-".len() + 16);
        assert!(here.starts_with("desilt-"), "{here}");
        assert_eq!(name(Path::new("")), "desilt-cbf29ce484222325");
    }

    #[test]
    fn claim_goes_by_the_folder_of_the_data() {
        let folder = tempfile::TempDir::new().unwrap();
        let other = tempfile::TempDir::new().unwrap();

        assert_eq!(has_a_way_in(claim(None).as_ref()), Some(false));
        let first = claim(Some(folder.path())).unwrap();
        let woken = listening(first);
        let over_the_same = claim(Some(folder.path())).is_none();
        let over_another = claim(Some(other.path())).is_some();

        assert!(over_the_same && over_another);
        assert_eq!(woken.try_recv(), Ok(Wake::Show));
    }
}
