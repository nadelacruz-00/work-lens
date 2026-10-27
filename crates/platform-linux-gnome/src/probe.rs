//! A read-only look at the extension, for `worklens doctor`.
//!
//! Unlike [`crate::GnomePlatform::connect`] this never pairs: it does not
//! touch the pair file and never sends `Pair`. It resolves the owner of the
//! extension's name (which must also own `org.gnome.Shell`, as the client
//! requires) and calls `GetInfo`, which changes nothing.

use std::time::Duration;

use crate::client::{BusTarget, bus_builder};
use crate::protocol::{self, BUS_NAME, INTERFACE, OBJECT_PATH, SHELL_NAME, method};

/// How long the probe waits for the bus and for `GetInfo`.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What [`probe_extension`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionProbeResult {
    /// The bus itself could not be reached (or answered).
    BusUnreachable(String),
    /// No extension owns the WorkLens name, or it is not gnome-shell's.
    Absent,
    /// Present and new enough, reporting this interface version.
    Present { interface: u32 },
    /// Present with an interface older than this build needs.
    TooOld { found: u32 },
}

/// Looks for the extension on `bus` without pairing with it.
pub async fn probe_extension(bus: &BusTarget) -> ExtensionProbeResult {
    match tokio::time::timeout(TIMEOUT, probe(bus)).await {
        Ok(result) => result,
        Err(_) => ExtensionProbeResult::BusUnreachable("timed out".into()),
    }
}

async fn probe(bus: &BusTarget) -> ExtensionProbeResult {
    use ExtensionProbeResult::{Absent, BusUnreachable, Present, TooOld};
    let builder = match bus_builder(bus) {
        Ok(b) => b,
        Err(e) => return BusUnreachable(e.to_string()),
    };
    let conn = match builder.method_timeout(TIMEOUT).build().await {
        Ok(c) => c,
        Err(e) => return BusUnreachable(e.to_string()),
    };
    let dbus = match zbus::fdo::DBusProxy::new(&conn).await {
        Ok(d) => d,
        Err(e) => return BusUnreachable(e.to_string()),
    };
    let (Ok(ext_name), Ok(shell_name)) = (BUS_NAME.try_into(), SHELL_NAME.try_into()) else {
        return BusUnreachable("bad bus name".into());
    };
    let Ok(owner) = dbus.get_name_owner(ext_name).await else {
        return Absent;
    };
    match dbus.get_name_owner(shell_name).await {
        Ok(shell) if shell == owner => {}
        _ => return Absent,
    }
    let reply = conn
        .call_method(
            Some(owner.as_str()),
            OBJECT_PATH,
            Some(INTERFACE),
            method::GET_INFO,
            &(),
        )
        .await;
    let json = match reply {
        Ok(msg) => msg.body().deserialize::<String>().ok(),
        Err(e) => return BusUnreachable(format!("GetInfo failed: {e}")),
    };
    // A reply without a usable version counts as version 0, as in the client.
    let found = json
        .as_deref()
        .and_then(protocol::parse_info_interface)
        .unwrap_or(0);
    match protocol::check_interface(found) {
        Ok(()) => Present { interface: found },
        Err(_) => TooOld { found },
    }
}
