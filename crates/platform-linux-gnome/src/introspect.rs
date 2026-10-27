//! A minimal reader for D-Bus introspection XML, enough to compare the
//! extension's `dbus.xml` (and a fake's introspection) with the client's
//! wire types so the two sides cannot drift.

/// Method or signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemberKind {
    Method,
    Signal,
}

/// One interface member with its argument signatures concatenated.
/// Signal arguments count as outputs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    pub kind: MemberKind,
    pub name: String,
    pub inputs: String,
    pub outputs: String,
}

/// Members of `interface` in `xml`, sorted by kind then name.
pub fn interface_members(xml: &str, interface: &str) -> Vec<Member> {
    let mut members = Vec::new();
    let mut in_interface = false;
    let mut current: Option<Member> = None;
    for tag in tags(xml) {
        let (closing, body) = match tag.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, tag),
        };
        let self_closing = body.ends_with('/');
        let body = body.trim_end_matches('/');
        let element = body.split_whitespace().next().unwrap_or_default();
        match (element, closing) {
            ("interface", false) => in_interface = attr(body, "name") == Some(interface),
            ("interface", true) => in_interface = false,
            ("method" | "signal", false) if in_interface => {
                let member = Member {
                    kind: if element == "method" {
                        MemberKind::Method
                    } else {
                        MemberKind::Signal
                    },
                    name: attr(body, "name").unwrap_or_default().to_owned(),
                    inputs: String::new(),
                    outputs: String::new(),
                };
                if self_closing {
                    members.push(member);
                } else {
                    current = Some(member);
                }
            }
            ("method" | "signal", true) => {
                if let Some(member) = current.take() {
                    members.push(member);
                }
            }
            ("arg", false) => {
                if let Some(member) = current.as_mut() {
                    let ty = attr(body, "type").unwrap_or_default();
                    let is_input =
                        member.kind == MemberKind::Method && attr(body, "direction") == Some("in");
                    if is_input {
                        member.inputs.push_str(ty);
                    } else {
                        member.outputs.push_str(ty);
                    }
                }
            }
            _ => {}
        }
    }
    members.sort();
    members
}

/// The inside of every element tag (`<...>`), skipping comments, the XML
/// declaration and the doctype.
fn tags(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |end| &after[end + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else {
            break;
        };
        let inner = &rest[1..end];
        if !inner.starts_with('!') && !inner.starts_with('?') {
            out.push(inner.trim());
        }
        rest = &rest[end + 1..];
    }
    out
}

/// The value of a double-quoted attribute.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let mut search = tag;
    loop {
        let at = search.find(&needle)?;
        let preceded_by_space = search[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        let value = &search[at + needle.len()..];
        if preceded_by_space {
            return value.find('"').map(|end| &value[..end]);
        }
        search = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{INTERFACE, method, signal, wire};
    use zbus::zvariant::Type;

    const DBUS_XML: &str = include_str!("../../../extensions/gnome-shell/dbus.xml");

    fn sig<T: Type>() -> String {
        T::SIGNATURE.to_string_no_parens()
    }

    fn m(kind: MemberKind, name: &str, inputs: String, outputs: String) -> Member {
        Member {
            kind,
            name: name.into(),
            inputs,
            outputs,
        }
    }

    /// Rule 7: the extension's XML and the client's wire types agree.
    #[test]
    fn dbus_xml_matches_the_client_wire_types() {
        use MemberKind::{Method, Signal};
        let mut expected = vec![
            m(
                Method,
                method::PAIR,
                sig::<wire::PairArgs<'_>>(),
                sig::<wire::PairReply>(),
            ),
            m(
                Method,
                method::GET_INFO,
                sig::<wire::GetInfoArgs>(),
                sig::<wire::GetInfoReply>(),
            ),
            m(
                Method,
                method::CAPTURE_FOCUSED,
                sig::<wire::CaptureArgs<'_>>(),
                sig::<wire::CaptureReply>(),
            ),
            m(
                Method,
                method::CAPTURE_WINDOW,
                sig::<wire::CaptureWindowArgs<'_>>(),
                sig::<wire::CaptureWindowReply>(),
            ),
            m(
                Method,
                method::PICK_WINDOW,
                sig::<wire::PickArgs<'_>>(),
                sig::<wire::PickReply>(),
            ),
            m(
                Method,
                method::SET_STATUS,
                sig::<wire::SetStatusArgs<'_>>(),
                sig::<wire::SetStatusReply>(),
            ),
            m(
                Method,
                method::GET_SETTINGS,
                sig::<wire::GetSettingsArgs<'_>>(),
                sig::<wire::GetSettingsReply>(),
            ),
            m(
                Method,
                method::SET_SETTINGS,
                sig::<wire::SetSettingsArgs<'_>>(),
                sig::<wire::SetSettingsReply>(),
            ),
            m(
                Signal,
                signal::FOCUS_CHANGED,
                String::new(),
                sig::<wire::StringSignal>(),
            ),
            m(
                Signal,
                signal::LOCKED,
                String::new(),
                sig::<wire::EmptySignal>(),
            ),
            m(
                Signal,
                signal::UNLOCKED,
                String::new(),
                sig::<wire::EmptySignal>(),
            ),
            m(
                Signal,
                signal::IDLE,
                String::new(),
                sig::<wire::EmptySignal>(),
            ),
            m(
                Signal,
                signal::ACTIVE,
                String::new(),
                sig::<wire::EmptySignal>(),
            ),
            m(
                Signal,
                signal::MENU_ACTION,
                String::new(),
                sig::<wire::StringSignal>(),
            ),
        ];
        expected.sort();
        assert_eq!(interface_members(DBUS_XML, INTERFACE), expected);
        // Spot-check the literal signatures too.
        assert_eq!(sig::<wire::CaptureArgs<'_>>(), "sbuu");
        assert_eq!(sig::<wire::CaptureReply>(), "ay");
        assert_eq!(sig::<wire::CaptureWindowArgs<'_>>(), "stbuu");
        assert_eq!(sig::<wire::CaptureWindowReply>(), "tay");
    }

    #[test]
    fn other_interfaces_and_comments_are_ignored() {
        let xml = r#"<!DOCTYPE node PUBLIC "x" "y">
<node>
  <!-- a comment with <method name="Nope"/> inside -->
  <interface name="other.Iface"><method name="X"><arg type="s" direction="in"/></method></interface>
  <interface name="my.Iface">
    <method name="Do">
      <arg type="s" direction="in" name="a"/>
      <arg type="u" direction="in" name="b"/>
      <arg type="ay" direction="out" name="c"/>
      <annotation name="org.freedesktop.DBus.Deprecated" value="false"/>
    </method>
    <signal name="Ping"/>
    <signal name="Said"><arg type="s" name="what"/></signal>
    <property name="P" type="s" access="read"/>
  </interface>
</node>"#;
        assert_eq!(
            interface_members(xml, "my.Iface"),
            vec![
                m(MemberKind::Method, "Do", "su".into(), "ay".into()),
                m(MemberKind::Signal, "Ping", String::new(), String::new()),
                m(MemberKind::Signal, "Said", String::new(), "s".into()),
            ]
        );
    }
}
