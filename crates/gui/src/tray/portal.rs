//! A dedicated bus connection ties the shortcut session to the user's opt-in.

use std::collections::HashMap;
use std::error::Error;
use std::thread;

use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt, future};
use zbus::names::{InterfaceName, MemberName};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, Message, MessageStream, Proxy, message::Type};

use super::{Relay, Wake};
use crate::locale::{message, tr};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const ID: &str = "show-desilt";

type Properties = HashMap<String, OwnedValue>;
type Bindings = Vec<(String, Properties)>;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug)]
pub struct Shortcut {
    updates: Receiver<Option<String>>,
    assigned: Assignment,
    pub status: String,
}

#[derive(Debug)]
enum Assignment {
    Pending,
    Unavailable,
    Bound(String),
}

impl Shortcut {
    pub fn start(relay: Relay, keys: &str) -> Self {
        let (send, updates) = async_channel::unbounded();
        let trigger = preferred(keys);
        let description = tr("Show Desilt").to_owned();
        let started = thread::Builder::new()
            .name("global-shortcuts".into())
            .spawn(move || {
                future::block_on(future::or(send.closed(), async {
                    let _ = listen(&send, &relay, &description, trigger.as_deref()).await;
                    send.try_send(None).ok();
                    relay.context.request_repaint();
                }));
            });
        Self::from_worker(updates, started.is_ok())
    }

    fn from_worker(updates: Receiver<Option<String>>, started: bool) -> Self {
        let mut shortcut = Self {
            updates,
            assigned: if started {
                Assignment::Pending
            } else {
                Assignment::Unavailable
            },
            status: String::new(),
        };
        shortcut.translate();
        shortcut
    }

    pub fn poll(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            self.assigned = update.map_or(Assignment::Unavailable, Assignment::Bound);
            self.translate();
        }
    }

    pub fn translate(&mut self) {
        self.status = match &self.assigned {
            Assignment::Pending => tr("Waiting for shortcut permission").to_owned(),
            Assignment::Unavailable => tr("Global shortcut unavailable").to_owned(),
            Assignment::Bound(description) => message("Global shortcut: {}", &[description]),
        };
    }
}

fn preferred(keys: &str) -> Option<String> {
    let mut parts = keys.split('+').map(str::trim);
    let key = parts.next_back()?;
    let mut trigger = String::new();
    for modifier in parts {
        trigger.push_str(match modifier.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => "CTRL+",
            "SHIFT" => "SHIFT+",
            "ALT" => "ALT+",
            "SUPER" | "META" | "WIN" => "LOGO+",
            _ => return None,
        });
    }
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        trigger.push_str(&key.to_ascii_lowercase());
    } else if key
        .to_ascii_uppercase()
        .strip_prefix('F')
        .and_then(|number| number.parse::<u8>().ok())
        .is_some_and(|number| (1..=35).contains(&number))
    {
        trigger.push_str(&key.to_ascii_uppercase());
    } else {
        return None;
    }
    Some(trigger)
}

fn description(bindings: Bindings) -> Option<String> {
    let (_, mut properties) = bindings.into_iter().find(|(id, _)| id == ID)?;
    String::try_from(properties.remove("trigger_description")?)
        .ok()
        .filter(|text| !text.trim().is_empty())
}

fn session_closed(signal: &Message, session: &OwnedObjectPath) -> bool {
    let header = signal.header();
    header.path() == Some(session)
        && header
            .interface()
            .is_some_and(|name| name.as_str() == "org.freedesktop.portal.Session")
        && header
            .member()
            .is_some_and(|name| name.as_str() == "Closed")
}

async fn response(
    signals: &mut MessageStream,
    handle: &OwnedObjectPath,
    session: Option<&OwnedObjectPath>,
) -> Result<Properties> {
    while let Some(signal) = signals.next().await {
        let signal = signal?;
        let header = signal.header();
        if header
            .interface()
            .is_some_and(|name| name.as_str() == "org.freedesktop.portal.Request")
            && header
                .member()
                .is_some_and(|name| name.as_str() == "Response")
            && header.path() == Some(handle)
        {
            let (code, results): (u32, Properties) = signal.body().deserialize()?;
            if code == 0 {
                return Ok(results);
            }
            break;
        }
        if session.is_some_and(|path| session_closed(&signal, path)) {
            break;
        }
    }
    Err("portal request cancelled".into())
}

async fn listen(
    updates: &Sender<Option<String>>,
    relay: &Relay,
    label: &str,
    trigger: Option<&str>,
) -> Result<()> {
    let connection = Connection::session().await?;
    let portal = Proxy::new(&connection, DESKTOP, ROOT, SHORTCUTS).await?;
    portal.get_property::<u32>("version").await?;
    let mut owners = portal.receive_owner_changed().await?;
    let owner = zbus::fdo::DBusProxy::new(&connection)
        .await?
        .get_name_owner(DESKTOP.try_into()?)
        .await?;
    // Subscribe before CreateSession so an immediate Response cannot overtake its method reply.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(owner)?
        .path_namespace(ROOT)?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, &connection, None).await?;
    future::or(
        async {
            owners.next().await;
            Err("portal disconnected".into())
        },
        async {
            let options = HashMap::from([("session_handle_token", Value::from("desilt"))]);
            let request: OwnedObjectPath = portal.call("CreateSession", &(options,)).await?;
            let mut created = response(&mut signals, &request, None).await?;
            // The portal returns a string here despite accepting an object path in BindShortcuts.
            let session = OwnedObjectPath::try_from(String::try_from(
                created.remove("session_handle").ok_or("missing session")?,
            )?)?;
            let mut shortcut = HashMap::from([("description", Value::from(label))]);
            if let Some(trigger) = trigger {
                shortcut.insert("preferred_trigger", Value::from(trigger));
            }
            let body = (&session, vec![(ID, shortcut)], "", Properties::new());
            let request: OwnedObjectPath = portal.call("BindShortcuts", &body).await?;
            let mut bound = response(&mut signals, &request, Some(&session)).await?;
            let bindings =
                Bindings::try_from(bound.remove("shortcuts").ok_or("missing bindings")?)?;
            updates.try_send(description(bindings))?;
            relay.context.request_repaint();
            while let Some(signal) = signals.next().await {
                let signal = signal?;
                let header = signal.header();
                let interface = header.interface().map(InterfaceName::as_str);
                let member = header.member().map(MemberName::as_str);
                if session_closed(&signal, &session) {
                    break;
                }
                if interface != Some(SHORTCUTS)
                    || header.path().is_none_or(|path| path.as_str() != ROOT)
                {
                    continue;
                }
                match member {
                    Some("Activated") => {
                        if let Some(wake) = activation(&signal, &session)? {
                            relay.pass(wake);
                        }
                    }
                    Some("ShortcutsChanged") => {
                        let (path, bindings): (OwnedObjectPath, Bindings) =
                            signal.body().deserialize()?;
                        if path == session {
                            updates.try_send(description(bindings))?;
                            relay.context.request_repaint();
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    )
    .await
}

fn activation(signal: &Message, session: &OwnedObjectPath) -> Result<Option<Wake>> {
    let (path, id, _, mut options): (OwnedObjectPath, String, u64, Properties) =
        signal.body().deserialize()?;
    if &path != session || id != ID {
        return Ok(None);
    }
    let token = options
        .remove("activation_token")
        .and_then(|value| String::try_from(value).ok());
    Ok(Some(token.map_or(Wake::Show, Wake::Activate)))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use zbus::blocking::{Connection as Bus, MessageIterator};

    use super::*;
    use crate::tray::testing::{next_call, private_bus};

    const CREATE: &str = "/org/freedesktop/portal/desktop/request/create";
    const BIND: &str = "/org/freedesktop/portal/desktop/request/bind";
    const SESSION: &str = "/org/freedesktop/portal/desktop/session/test";
    const REQUEST: &str = "org.freedesktop.portal.Request";

    struct Portal {
        bus: Bus,
        messages: MessageIterator,
        shortcut: Shortcut,
        wakes: mpsc::Receiver<Wake>,
    }

    impl Portal {
        fn start(keys: &str) -> Self {
            let bus = Bus::session().unwrap();
            let mut messages = MessageIterator::from(&bus);
            bus.request_name(DESKTOP).unwrap();
            let (send, wakes) = mpsc::channel();
            let relay = Relay::new(send, eframe::egui::Context::default());
            let shortcut = Shortcut::start(relay, keys);
            let version = next_call(&mut messages, "GetAll");
            assert_eq!(version.body().deserialize::<String>().unwrap(), SHORTCUTS);
            bus.reply(
                &version.header(),
                &HashMap::from([("version", Value::from(1_u32))]),
            )
            .unwrap();
            Self {
                bus,
                messages,
                shortcut,
                wakes,
            }
        }

        fn create(&mut self, code: u32, handle: Option<Value<'_>>) {
            let call = next_call(&mut self.messages, "CreateSession");
            let options: Properties = call.body().deserialize().unwrap();
            assert_eq!(
                <&str>::try_from(&options["session_handle_token"]).unwrap(),
                "desilt"
            );
            let results: HashMap<_, _> = handle
                .into_iter()
                .map(|value| ("session_handle", value))
                .collect();
            self.bus
                .emit_signal(None::<&str>, CREATE, REQUEST, "Response", &(code, results))
                .unwrap();
            self.bus
                .reply(&call.header(), &OwnedObjectPath::try_from(CREATE).unwrap())
                .unwrap();
        }

        fn expect_binding(&mut self, trigger: Option<&str>) {
            let call = next_call(&mut self.messages, "BindShortcuts");
            let (session, bindings, parent, options): (
                OwnedObjectPath,
                Bindings,
                String,
                Properties,
            ) = call.body().deserialize().unwrap();
            assert_eq!(session.as_str(), SESSION);
            assert!(parent.is_empty() && options.is_empty());
            assert_eq!(bindings.len(), 1);
            let (id, requested) = &bindings[0];
            assert_eq!(id, ID);
            assert_eq!(
                <&str>::try_from(&requested["description"]).unwrap(),
                "Show Desilt"
            );
            assert_eq!(
                requested
                    .get("preferred_trigger")
                    .map(|value| <&str>::try_from(value).unwrap()),
                trigger
            );
            self.bus
                .reply(&call.header(), &OwnedObjectPath::try_from(BIND).unwrap())
                .unwrap();
        }

        fn close(&self) {
            self.bus
                .emit_signal(
                    None::<&str>,
                    SESSION,
                    "org.freedesktop.portal.Session",
                    "Closed",
                    &Properties::new(),
                )
                .unwrap();
        }

        fn expect_status(&mut self, expected: &str) {
            while self.shortcut.updates.is_empty() && !self.shortcut.updates.is_closed() {
                thread::yield_now();
            }
            self.shortcut.poll();
            assert_eq!(self.shortcut.status, expected);
        }
    }

    fn assigned(keys: &str) -> Bindings {
        let value = Value::from(keys).try_to_owned().unwrap();
        vec![(
            ID.to_owned(),
            Properties::from([("trigger_description".into(), value)]),
        )]
    }

    #[test]
    fn portal_binds_updates_and_activates_until_session_close() {
        private_bus(|| {
            let mut portal = Portal::start("Ctrl+D");
            portal.create(0, Some(SESSION.into()));
            portal.expect_binding(Some("CTRL+d"));
            portal
                .bus
                .emit_signal(
                    None::<&str>,
                    CREATE,
                    REQUEST,
                    "Response",
                    &(1_u32, Properties::new()),
                )
                .unwrap();
            let results = HashMap::from([("shortcuts", Value::from(assigned("Ctrl+D")))]);
            portal
                .bus
                .emit_signal(None::<&str>, BIND, REQUEST, "Response", &(0_u32, results))
                .unwrap();
            portal.expect_status("Global shortcut: Ctrl+D");
            let session = OwnedObjectPath::try_from(SESSION).unwrap();
            portal
                .bus
                .emit_signal(None::<&str>, SESSION, SHORTCUTS, "Activated", &())
                .unwrap();
            portal
                .bus
                .emit_signal(None::<&str>, ROOT, SHORTCUTS, "Deactivated", &())
                .unwrap();
            portal
                .bus
                .emit_signal(
                    None::<&str>,
                    ROOT,
                    SHORTCUTS,
                    "ShortcutsChanged",
                    &(&session, assigned("Alt+F8")),
                )
                .unwrap();
            portal.expect_status("Global shortcut: Alt+F8");
            let other =
                OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/session/other").unwrap();
            portal
                .bus
                .emit_signal(
                    None::<&str>,
                    ROOT,
                    SHORTCUTS,
                    "ShortcutsChanged",
                    &(&other, assigned("Ctrl+K")),
                )
                .unwrap();
            portal
                .bus
                .emit_signal(
                    None::<&str>,
                    ROOT,
                    SHORTCUTS,
                    "Activated",
                    &(&other, ID, 41_u64, Properties::new()),
                )
                .unwrap();
            let options = HashMap::from([("activation_token", Value::from("granted"))]);
            portal
                .bus
                .emit_signal(
                    None::<&str>,
                    ROOT,
                    SHORTCUTS,
                    "Activated",
                    &(&session, ID, 42_u64, options),
                )
                .unwrap();
            assert_eq!(
                portal.wakes.recv_timeout(Duration::from_secs(5)).unwrap(),
                Wake::Activate("granted".into())
            );
            portal.shortcut.poll();
            assert_eq!(portal.shortcut.status, "Global shortcut: Alt+F8");
            portal.close();
            portal.expect_status("Global shortcut unavailable");
        });
    }

    #[test]
    fn missing_or_invalid_session_handle_never_reaches_binding() {
        private_bus(|| {
            for handle in [
                None,
                Some(Value::from(42_u32)),
                Some(Value::from("not/an/object/path")),
            ] {
                let mut portal = Portal::start("Ctrl+D");
                portal.create(0, handle);
                portal.expect_status("Global shortcut unavailable");
                assert!(portal.bus.release_name(DESKTOP).unwrap());
            }
        });
    }

    #[test]
    fn cancellation_closure_during_binding_and_owner_loss_end_the_shortcut() {
        private_bus(|| {
            let mut portal = Portal::start("Ctrl+D");
            portal.create(1, None);
            portal.expect_status("Global shortcut unavailable");
            assert!(portal.bus.release_name(DESKTOP).unwrap());
            drop(portal);
            let mut portal = Portal::start("Ctrl+Insert");
            portal.create(0, Some(SESSION.into()));
            portal.expect_binding(None);
            portal.close();
            portal.expect_status("Global shortcut unavailable");
            assert!(portal.bus.release_name(DESKTOP).unwrap());
            drop(portal);
            let mut portal = Portal::start("Ctrl+D");
            portal.create(0, Some(SESSION.into()));
            portal.expect_binding(Some("CTRL+d"));
            assert!(portal.bus.release_name(DESKTOP).unwrap());
            portal.expect_status("Global shortcut unavailable");
        });
    }

    #[test]
    fn accepts_only_activations_of_our_action_in_our_session() {
        let session = OwnedObjectPath::try_from("/test/session").unwrap();
        let other = OwnedObjectPath::try_from("/test/other").unwrap();
        let signal = |id: &str, options: Properties| {
            Message::signal(ROOT, SHORTCUTS, "Activated")
                .unwrap()
                .build(&(&session, id, 42_u64, options))
                .unwrap()
        };
        let token = OwnedValue::try_from(Value::from("test-token")).unwrap();
        let activated = signal(ID, Properties::from([("activation_token".into(), token)]));
        assert_eq!(
            activation(&activated, &session).unwrap(),
            Some(Wake::Activate("test-token".into()))
        );
        assert_eq!(activation(&activated, &other).unwrap(), None);
        assert_eq!(
            activation(&signal("other", Properties::new()), &session).unwrap(),
            None
        );
        assert_eq!(
            activation(&signal(ID, Properties::new()), &session).unwrap(),
            Some(Wake::Show)
        );
    }

    #[test]
    fn suggests_xdg_keys_without_guessing_unknown_key_names() {
        assert_eq!(preferred("Win+D").as_deref(), Some("LOGO+d"));
        assert_eq!(preferred("Unknown+D"), None);
        assert_eq!(preferred("Ctrl+Alt+D").as_deref(), Some("CTRL+ALT+d"));
        assert_eq!(preferred("Ctrl+Shift+F9").as_deref(), Some("CTRL+SHIFT+F9"));
        assert_eq!(preferred("Ctrl+Invalid"), None);
    }

    #[test]
    fn unavailable_worker_does_not_leave_permission_pending() {
        let (_, updates) = async_channel::unbounded();
        let shortcut = Shortcut::from_worker(updates, false);
        assert_eq!(shortcut.status, "Global shortcut unavailable");
    }

    #[test]
    fn reports_only_the_trigger_returned_for_desilt() {
        let binding = |id: &str, key: &'static str| {
            let value = OwnedValue::try_from(Value::from(key)).unwrap();
            (
                id.to_owned(),
                Properties::from([("trigger_description".into(), value)]),
            )
        };
        assert_eq!(description(vec![binding("other", "Ctrl+D")]), None);
        assert_eq!(description(vec![binding(ID, "")]), None);
        assert_eq!(
            description(vec![binding(ID, "Alt+F8")]).as_deref(),
            Some("Alt+F8")
        );
    }
}
