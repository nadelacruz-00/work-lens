//! logind sleep and wake: `PrepareForSleep(b)` on the system bus becomes
//! `Session(Sleep)` / `Session(Wake)`. Independent of the extension, so it
//! works with the extension absent. An unreachable system bus is one
//! warning and no events (lock and idle still work through the extension).

use std::sync::Arc;

use worklens_platform::{PlatformEvent, SessionSignal};
use zbus::{Connection, MatchRule, MessageStream};

use crate::client::{BusTarget, EventQueue, bus_builder, next_message};

const LOGIN1_NAME: &str = "org.freedesktop.login1";
const LOGIN1_PATH: &str = "/org/freedesktop/login1";
const LOGIN1_INTERFACE: &str = "org.freedesktop.login1.Manager";
const PREPARE_FOR_SLEEP: &str = "PrepareForSleep";

/// The signal for `PrepareForSleep(sleeping)`.
pub(crate) fn signal_for(sleeping: bool) -> SessionSignal {
    if sleeping {
        SessionSignal::Sleep
    } else {
        SessionSignal::Wake
    }
}

/// Connects to `target` and subscribes to `PrepareForSleep`. The
/// subscription exists when this returns. `None` (after one warning) when
/// the bus cannot be reached or the subscription fails.
pub(crate) async fn subscribe(target: &BusTarget) -> Option<(Connection, MessageStream)> {
    match try_subscribe(target).await {
        Ok(subscribed) => Some(subscribed),
        Err(e) => {
            tracing::warn!("sleep and wake will not be reported: {e}");
            None
        }
    }
}

async fn try_subscribe(target: &BusTarget) -> zbus::Result<(Connection, MessageStream)> {
    let conn = bus_builder(target)?.build().await?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(LOGIN1_NAME)?
        .interface(LOGIN1_INTERFACE)?
        .path(LOGIN1_PATH)?
        .member(PREPARE_FOR_SLEEP)?
        .build();
    let stream = MessageStream::for_match_rule(rule, &conn, None).await?;
    Ok((conn, stream))
}

/// Turns each `PrepareForSleep` into a session event until the stream ends.
pub(crate) async fn pump(conn: Connection, mut stream: MessageStream, events: Arc<EventQueue>) {
    let _conn = conn;
    while let Some(msg) = next_message(&mut stream).await {
        let Ok(msg) = msg else { continue };
        match msg.body().deserialize::<(bool,)>() {
            Ok((sleeping,)) => events.push(PlatformEvent::Session(signal_for(sleeping))),
            Err(_) => tracing::warn!("dropping PrepareForSleep with an unexpected signature"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn true_is_sleep_and_false_is_wake() {
        assert_eq!(signal_for(true), SessionSignal::Sleep);
        assert_eq!(signal_for(false), SessionSignal::Wake);
    }
}
