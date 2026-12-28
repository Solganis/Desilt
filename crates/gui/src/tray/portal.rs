//! A dedicated bus connection ties the shortcut session to the user's opt-in.

use std::collections::HashMap;
use std::error::Error;
use std::thread;

use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt, future};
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
        let mut shortcut = Self {
            updates,
            assigned: if started.is_ok() {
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
                let interface = header.interface().map(|name| name.as_str());
                let member = header.member().map(|name| name.as_str());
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
    use super::*;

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
        assert_eq!(preferred("Ctrl+Alt+D").as_deref(), Some("CTRL+ALT+d"));
        assert_eq!(preferred("Ctrl+Shift+F9").as_deref(), Some("CTRL+SHIFT+F9"));
        assert_eq!(preferred("Ctrl+Invalid"), None);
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
