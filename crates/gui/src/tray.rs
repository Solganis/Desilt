//! The program in the tray: what its sign there and keys that work from anywhere ask of the
//! window.

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::Sender;

use eframe::egui::Context;
use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::HotKey;

#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
pub mod system;

#[cfg(target_os = "linux")]
pub mod activation;
#[cfg(target_os = "linux")]
pub mod portal;

/// The keys that show and hide the window from anywhere, until the settings name others.
pub const KEYS: &str = "Ctrl+Alt+D";

fn hold(keys: &str) -> Result<GlobalHotKeyManager, Box<dyn Error>> {
    use crate::locale::message;

    let Ok(hotkey) = keys.parse::<HotKey>() else {
        return Err(message("`{}` names no keys", &[&keys]).into());
    };
    let manager = GlobalHotKeyManager::new()?;
    if manager.register(hotkey).is_err() {
        return Err(message("{} is not free, another program may hold it", &[&keys]).into());
    }
    Ok(manager)
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), derive(Copy))]
pub enum Wake {
    #[cfg(target_os = "linux")]
    Activate(String),
    Show,
    /// To hide the window when it is shown, and to show it when it is hidden.
    Toggle,
    /// To bring the window to the front, or to hide it when it is there already.
    Summon,
    #[cfg(target_os = "linux")]
    TrayLost,
    Quit,
}

/// Takes what was asked outside the window to it. A hidden window draws no frame until asked to.
#[derive(Debug, Clone)]
pub struct Relay {
    wakes: Sender<Wake>,
    context: Context,
}

impl Relay {
    pub fn new(wakes: Sender<Wake>, context: Context) -> Self {
        Self { wakes, context }
    }

    pub fn pass(&self, wake: Wake) -> bool {
        if self.wakes.send(wake).is_err() {
            return false;
        }
        self.context.request_repaint();
        true
    }
}

/// The sign of the program in the tray. Dropping it takes it out of there and frees the keys.
pub trait Sign {
    /// What the sign says under the pointer.
    fn say(&self, tip: &str);
}

pub struct InTray {
    pub sign: Box<dyn Sign>,
    /// Why the keys do not work, when they do not.
    pub no_keys: Option<String>,
}

impl fmt::Debug for InTray {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = formatter.debug_struct("InTray");
        shown
            .field("no_keys", &self.no_keys)
            .finish_non_exhaustive()
    }
}

/// Puts the program in the tray. The text names the keys that show and hide the window, and
/// an empty one asks for none.
pub type Put = fn(Relay, &str) -> Result<InTray, Box<dyn Error>>;

/// Has the memory of a window that hid released a moment later, unless the count of its hides
/// and shows has moved on by then.
pub type Rest = fn(Arc<AtomicU64>);

#[cfg(test)]
pub mod testing {
    use std::cell::RefCell;

    use super::*;

    #[cfg(target_os = "linux")]
    pub fn next_call(
        messages: &mut zbus::blocking::MessageIterator,
        method: &str,
    ) -> zbus::Message {
        let call = messages
            .map(Result::unwrap)
            .find(|message| message.message_type() == zbus::message::Type::MethodCall)
            .unwrap();
        assert_eq!(call.header().member().unwrap().as_str(), method);
        call
    }

    #[cfg(target_os = "linux")]
    pub fn private_bus(test: fn()) {
        private_session(false, test);
    }

    #[cfg(target_os = "linux")]
    pub fn private_session(x11: bool, test: fn()) {
        use std::process::Command;

        let current = std::thread::current();
        let name = current.name().unwrap();
        if std::env::var("DESILT_BUS_TEST").as_deref() == Ok(name) {
            test();
            return;
        }
        // No service directories: a missing portal must never start a real desktop service.
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("bus.conf");
        std::fs::write(
            &config,
            r#"<busconfig>
            <type>session</type><listen>unix:tmpdir=/tmp</listen>
            <policy context="default">
                <allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/>
            </policy>
        </busconfig>"#,
        )
        .unwrap();
        let mut command = if x11 {
            let mut command = Command::new("xvfb-run");
            command.args(["-a", "dbus-run-session"]);
            command
        } else {
            Command::new("dbus-run-session")
        };
        let output = command
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY")
            .env_remove("WAYLAND_DISPLAY")
            .arg(format!("--config-file={}", config.display()))
            .args(["--", "timeout", "30s"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("DESILT_BUS_TEST", name)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
    }

    thread_local! {
        /// What the stand-in of the tray was told, and when it was taken out.
        pub static HEARD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static RELAY: RefCell<Option<Relay>> = const { RefCell::new(None) };
        /// The count of hides and shows at each time the memory was asked to be released.
        static RESTED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }

    struct StandIn;

    impl Sign for StandIn {
        fn say(&self, tip: &str) {
            HEARD.with_borrow_mut(|heard| heard.push(format!("says {tip}")));
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            HEARD.with_borrow_mut(|heard| heard.push("taken out".to_owned()));
        }
    }

    fn in_tray(relay: Relay, keys: &str, no_keys: Option<&str>) -> InTray {
        HEARD.with_borrow_mut(|heard| heard.push(format!("put with {keys}")));
        RELAY.set(Some(relay));
        InTray {
            sign: Box::new(StandIn),
            no_keys: no_keys.map(str::to_owned),
        }
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it stands in for the tray of the system, which may refuse"
    )]
    pub fn put(relay: Relay, keys: &str) -> Result<InTray, Box<dyn Error>> {
        Ok(in_tray(relay, keys, None))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it stands in for the tray of the system, which may refuse"
    )]
    pub fn put_without_keys(relay: Relay, keys: &str) -> Result<InTray, Box<dyn Error>> {
        let taken = format!("{keys} is not free, another program may hold it");
        Ok(in_tray(relay, keys, Some(&taken)))
    }

    pub fn refuse(_: Relay, _: &str) -> Result<InTray, Box<dyn Error>> {
        Err("the system has no tray".into())
    }

    /// Asks the window what the tray or the keys would.
    pub fn wake(wake: Wake) {
        RELAY.with_borrow(|relay| {
            if let Some(relay) = relay {
                relay.pass(wake);
            }
        });
    }

    pub fn heard() -> Vec<String> {
        HEARD.with_borrow_mut(std::mem::take)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "it stands in for what hands the count to a thread"
    )]
    pub fn rest(moves: Arc<AtomicU64>) {
        let at = moves.load(std::sync::atomic::Ordering::Relaxed);
        RESTED.with_borrow_mut(|rested| rested.push(at));
    }

    pub fn rested() -> Vec<u64> {
        RESTED.with_borrow_mut(std::mem::take)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn unknown_keys_are_rejected_before_contacting_the_desktop() {
        let error = hold("Ctrl+NoSuchKey").err().unwrap();
        assert_eq!(error.to_string(), "`Ctrl+NoSuchKey` names no keys");
    }

    #[test]
    fn relay_takes_a_wake_to_the_window_and_asks_it_for_a_frame() {
        let (wakes, woken) = mpsc::channel();
        let context = Context::default();
        let relay = Relay::new(wakes, context.clone());
        let frames_asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&frames_asked);
        context.set_request_repaint_callback(move |_| {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        let asked_before = frames_asked.load(Ordering::Relaxed);

        assert!(relay.pass(Wake::Summon));
        assert!(relay.pass(Wake::Quit));

        assert_eq!(asked_before, 0);
        assert!(frames_asked.load(Ordering::Relaxed) > 0);
        assert_eq!(
            woken.try_iter().collect::<Vec<_>>(),
            [Wake::Summon, Wake::Quit]
        );
        drop(woken);
        let before = frames_asked.load(Ordering::Relaxed);
        assert!(!relay.pass(Wake::Show));
        assert_eq!(frames_asked.load(Ordering::Relaxed), before);
    }

    #[test]
    fn what_is_in_the_tray_shows_why_its_keys_do_not_work() {
        let (wakes, woken) = mpsc::channel();
        let relay = Relay::new(wakes, Context::default());

        testing::wake(Wake::Quit);
        let in_tray = testing::put_without_keys(relay.clone(), "Ctrl+Alt+D").unwrap();
        testing::wake(Wake::Show);
        assert_eq!(woken.try_iter().collect::<Vec<_>>(), [Wake::Show]);
        let refused = testing::refuse(relay, "Ctrl+Alt+D").unwrap_err();

        let shown = format!("{in_tray:?}");
        assert_eq!(
            shown,
            r#"InTray { no_keys: Some("Ctrl+Alt+D is not free, another program may hold it"), .. }"#
        );
        assert_eq!(refused.to_string(), "the system has no tray");
    }
}
