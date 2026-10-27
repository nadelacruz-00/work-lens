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
/// How long the system bus gets to answer before sleep events are given up.
const SUBSCRIBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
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
    subscribe_within(target, SUBSCRIBE_TIMEOUT).await
}

async fn subscribe_within(
    target: &BusTarget,
    limit: std::time::Duration,
) -> Option<(Connection, MessageStream)> {
    match tokio::time::timeout(limit, try_subscribe(target)).await {
        Ok(Ok(subscribed)) => Some(subscribed),
        Ok(Err(e)) => {
            tracing::warn!(
                code = "sleep_unavailable",
                "sleep and wake will not be reported: {e}"
            );
            None
        }
        Err(_) => {
            tracing::warn!(
                code = "sleep_bus_timeout",
                "system bus did not answer; sleep and wake will not be reported"
            );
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
            Err(_) => tracing::warn!(
                code = "sleep_bad_signature",
                "dropping PrepareForSleep with an unexpected signature"
            ),
        }
    }
    tracing::warn!(
        code = "sleep_bus_ended",
        "system bus connection ended; sleep and wake are no longer reported"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_bus_that_never_answers_is_given_up_on_at_the_timeout() {
        // A socket that accepts connections and never speaks D-Bus.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mute");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let target = BusTarget::Address(format!("unix:path={}", path.display()));
        let started = std::time::Instant::now();
        let got = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            subscribe_within(&target, std::time::Duration::from_millis(200)),
        )
        .await
        .expect("subscribe_within ignored its limit");
        assert!(got.is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn true_is_sleep_and_false_is_wake() {
        assert_eq!(signal_for(true), SessionSignal::Sleep);
        assert_eq!(signal_for(false), SessionSignal::Wake);
    }
}
