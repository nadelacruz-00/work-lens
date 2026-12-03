//! Browser window-title rules (port of V1 `BrowserWindowRules`).

const BROWSER_APPS: &[&str] = &[
    // V1 Windows process names.
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "arc",
    "chromium",
    // Linux app ids.
    "chromium-browser",
    "org.chromium.Chromium",
    "brave-browser",
    "com.brave.Browser",
    "org.mozilla.firefox",
    "zen",
    "app.zen_browser.zen",
    "google-chrome",
    // R15 Linux/Flatpak ids.
    "firefox-esr",
    "librewolf",
    "com.google.Chrome",
    "com.microsoft.Edge",
    "com.vivaldi.Vivaldi",
    "io.gitlab.librewolf-community",
    // Ids with no separate browser token.
    "com.github.Eloston.UngoogledChromium",
    "firefoxdeveloperedition",
    "qutebrowser",
    "org.qutebrowser.qutebrowser",
    "torbrowser",
    "tor-browser",
    "org.torproject.torbrowser-launcher",
    // M6: single-token ids no browser token catches.
    "net.mullvad.MullvadBrowser",
    "mullvadbrowser",
    "palemoon",
    "seamonkey",
    "org.kde.konqueror",
    "konqueror",
    "midori",
    "ladybird",
    "cromite",
    // macOS bundle ids with no browser token. Safari has no WorkLens
    // extension, so no profile can authorise it: its windows stay hidden.
    "com.apple.Safari",
    "com.apple.SafariTechnologyPreview",
    "org.mozilla.nightly",
    "org.mozilla.firefoxdeveloperedition",
    "com.kagi.kagimacOS",
    "com.sigmaos.sigmaos.macos",
    "net.imput.helium",
];

/// Lower-case whole tokens of an app id (split on `.`, `-`, `_` and
/// whitespace) that mark it as a browser, so an unrecognised browser is gated
/// rather than waved through (R15, refined by R17 to whole tokens so
/// `zenity`, `cooperative` or `FileBrowser` are not browsers).
const BROWSER_TOKENS: &[&str] = &[
    "firefox",
    "chrome",
    "chromium",
    "brave",
    "vivaldi",
    "edge",
    "msedge",
    "edgemac",
    "librewolf",
    "zen",
    "opera",
    "browser",
    "waterfox",
    "floorp",
    "falkon",
    "epiphany",
];

/// A token longer than `browser` that ends in it (`mullvadbrowser`) is a
/// browser too (M6), except these non-browsers.
const NOT_BROWSER_TOKENS: &[&str] = &["filebrowser", "sqlitebrowser", "dbbrowser"];

const BROWSER_SUFFIXES: &[&str] = &[
    // Linux: Firefox and Zen join title parts with an em dash (U+2014).
    " \u{2014} Mozilla Firefox",
    " \u{2014} Mozilla Firefox Private Browsing",
    " \u{2014} Zen Browser",
    " \u{2014} Zen",
    " - Google Chrome",
    " - Microsoft Edge",
    " - Mozilla Firefox",
    " - Mozilla Firefox Private Browsing",
    " - Brave",
    " - Opera",
    " - Vivaldi",
    " - Arc",
    " - Chromium",
];

/// True when `app` (process name, app id or window class; case-insensitive,
/// trimmed) is or may be a browser. Fails closed: besides the explicit list,
/// an id with a browser token ([`BROWSER_TOKENS`]), a token longer than
/// `browser` that ends in it (except `NOT_BROWSER_TOKENS`) and a PWA window
/// (`crx_*`, `chrome-<id>-<profile>`, `chromium-…`, `brave-…`, `FFPWA-*`) count, so an
/// unrecognised browser goes through the browser gate instead of being
/// captured unchecked.
pub fn is_browser(app: &str) -> bool {
    let app = app.trim();
    if app.is_empty() {
        return false;
    }
    if BROWSER_APPS.iter().any(|b| b.eq_ignore_ascii_case(app)) {
        return true;
    }
    let lower = app.to_ascii_lowercase();
    is_pwa(&lower)
        || lower
            .split(|c: char| matches!(c, '.' | '-' | '_') || c.is_whitespace())
            .any(|t| {
                BROWSER_TOKENS.contains(&t)
                    || (t.len() > "browser".len()
                        && t.ends_with("browser")
                        && !NOT_BROWSER_TOKENS.contains(&t))
            })
}

/// The browser a profile is bound to (rulings S2, S9): an event from a
/// profile may only authorise a window of the same family. Every distinct
/// browser is its own family (a Zen profile never authorises a Firefox
/// window); variants and Flatpak ids map to their base browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowserFamily {
    Firefox,
    Zen,
    LibreWolf,
    Waterfox,
    Floorp,
    Chromium,
    Chrome,
    Brave,
    Vivaldi,
    Edge,
    Opera,
}

/// Whole lower-case id tokens naming a family (rulings S2, S9).
const FAMILY_TOKENS: &[(&str, BrowserFamily)] = &[
    ("firefox", BrowserFamily::Firefox),
    ("firefoxdeveloperedition", BrowserFamily::Firefox),
    ("zen", BrowserFamily::Zen),
    ("librewolf", BrowserFamily::LibreWolf),
    ("waterfox", BrowserFamily::Waterfox),
    ("floorp", BrowserFamily::Floorp),
    ("chromium", BrowserFamily::Chromium),
    ("chrome", BrowserFamily::Chrome),
    ("brave", BrowserFamily::Brave),
    ("vivaldi", BrowserFamily::Vivaldi),
    ("edge", BrowserFamily::Edge),
    ("msedge", BrowserFamily::Edge),
    // macOS: com.microsoft.edgemac (and its .Beta, .Dev, .Canary ids).
    ("edgemac", BrowserFamily::Edge),
    ("opera", BrowserFamily::Opera),
];

impl BrowserFamily {
    /// The canonical lower-case name; [`browser_family`] maps it back to
    /// `self`. The native host reports this as `hostHello.browser`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Firefox => "firefox",
            Self::Zen => "zen",
            Self::LibreWolf => "librewolf",
            Self::Waterfox => "waterfox",
            Self::Floorp => "floorp",
            Self::Chromium => "chromium",
            Self::Chrome => "chrome",
            Self::Brave => "brave",
            Self::Vivaldi => "vivaldi",
            Self::Edge => "edge",
            Self::Opera => "opera",
        }
    }

    /// Firefox-based: Firefox can show the profile name as one more title
    /// segment (ruling S3).
    fn is_gecko(self) -> bool {
        matches!(
            self,
            Self::Firefox | Self::Zen | Self::LibreWolf | Self::Waterfox | Self::Floorp
        )
    }
}

/// A PWA window id, lower-case: `crx_*`, `FFPWA-*`, or `chrome-`,
/// `chromium-` or `brave-` followed by a 32-letter app id (`a`-`p`) and
/// optionally `-<profile>` (`-Default`, `-Profile_1`, ...).
fn is_pwa(lower: &str) -> bool {
    if lower.starts_with("crx_") || lower.starts_with("ffpwa-") {
        return true;
    }
    let Some(rest) = ["chrome-", "chromium-", "brave-"]
        .iter()
        .find_map(|p| lower.strip_prefix(p))
    else {
        return false;
    };
    // Byte-wise: `rest` may hold any UTF-8, and byte 32 need not be a
    // character boundary.
    let rest = rest.as_bytes();
    rest.get(..32)
        .is_some_and(|id| id.iter().all(|b| (b'a'..=b'p').contains(b)))
        && matches!(rest.get(32), None | Some(b'-'))
}

/// The family of a browser id: a window app id, or the browser name the
/// native host reported (case-insensitive, trimmed). Tokens are split as in
/// [`is_browser`] and matched whole (R17), so `zenity` or `edgedb` have no
/// family. `None` — the profile can authorise nothing — for an unmapped
/// browser, for an id naming two families and for a PWA window, whose
/// browser and profile cannot be told (fail closed).
pub fn browser_family(id: &str) -> Option<BrowserFamily> {
    let lower = id.trim().to_ascii_lowercase();
    if is_pwa(&lower) {
        return None;
    }
    let mut found = None;
    for token in lower.split(|c: char| matches!(c, '.' | '-' | '_') || c.is_whitespace()) {
        let Some(&(_, family)) = FAMILY_TOKENS.iter().find(|(t, _)| *t == token) else {
            continue;
        };
        match found {
            Some(f) if f != family => return None,
            _ => found = Some(family),
        }
    }
    found
}

/// Turns a window title into a rule pattern: drops the browser's own suffix (for browsers),
/// then truncates to `max_len` characters.
pub fn sanitize_title_pattern(app: &str, title: &str, max_len: usize) -> String {
    let mut pattern = title.trim().to_string();

    if is_browser(app)
        && let Some((remainder, suffix)) = split_browser_suffix(title)
    {
        // A window titled only " - Google Chrome" is the browser itself, so match that.
        pattern = if remainder.is_empty() {
            suffix
                .trim_start_matches([' ', '-', '\u{2014}'])
                .trim()
                .to_string()
        } else {
            remainder.to_string()
        };
    }

    if pattern.is_empty() {
        pattern = title.trim().to_string();
    }
    truncate_chars(pattern, max_len)
}

/// The first [`BROWSER_SUFFIXES`] entry `title` ends with (case-insensitive,
/// trailing whitespace ignored), and the trimmed text before it.
fn split_browser_suffix(title: &str) -> Option<(&str, &'static str)> {
    let trimmed_end = title.trim_end();
    BROWSER_SUFFIXES.iter().find_map(|suffix| {
        let cut = trimmed_end.len().checked_sub(suffix.len())?;
        (trimmed_end.is_char_boundary(cut) && trimmed_end[cut..].eq_ignore_ascii_case(suffix))
            .then(|| (trimmed_end[..cut].trim(), *suffix))
    })
}

/// Cut to `max_len` characters, trimming the end of a cut string.
fn truncate_chars(pattern: String, max_len: usize) -> String {
    if pattern.chars().count() <= max_len {
        pattern
    } else {
        pattern
            .chars()
            .take(max_len)
            .collect::<String>()
            .trim_end()
            .to_string()
    }
}

/// Window-title suffixes each browser itself adds (S9: the gate strips only
/// the window's own browser's suffix). Firefox-based browsers join with an
/// em dash and their brand name; Chromium-based ones with `" - <brand>"`.
const FAMILY_SUFFIXES: &[(BrowserFamily, &str)] = &[
    (BrowserFamily::Firefox, " \u{2014} Mozilla Firefox"),
    (
        BrowserFamily::Firefox,
        " \u{2014} Mozilla Firefox Private Browsing",
    ),
    (
        BrowserFamily::Firefox,
        " \u{2014} Firefox Developer Edition",
    ),
    (BrowserFamily::Firefox, " - Mozilla Firefox"),
    (
        BrowserFamily::Firefox,
        " - Mozilla Firefox Private Browsing",
    ),
    (BrowserFamily::Zen, " \u{2014} Zen Browser"),
    (BrowserFamily::Zen, " \u{2014} Zen"),
    (BrowserFamily::LibreWolf, " \u{2014} LibreWolf"),
    (BrowserFamily::Waterfox, " \u{2014} Waterfox"),
    (BrowserFamily::Floorp, " \u{2014} Floorp"),
    (BrowserFamily::Chromium, " - Chromium"),
    (BrowserFamily::Chrome, " - Google Chrome"),
    (BrowserFamily::Brave, " - Brave"),
    (BrowserFamily::Vivaldi, " - Vivaldi"),
    (BrowserFamily::Edge, " - Microsoft Edge"),
    (BrowserFamily::Opera, " - Opera"),
];

/// Separator Firefox puts before the profile name it shows in the title.
const PROFILE_SEPARATOR: &str = " \u{2014} ";

/// The first of `family`'s own suffixes `title` ends with
/// (case-insensitive, trailing whitespace ignored), and the trimmed text
/// before it.
fn split_own_suffix(title: &str, family: BrowserFamily) -> Option<(&str, &'static str)> {
    let trimmed_end = title.trim_end();
    FAMILY_SUFFIXES
        .iter()
        .filter(|(f, _)| *f == family)
        .find_map(|(_, suffix)| {
            let cut = trimmed_end.len().checked_sub(suffix.len())?;
            (trimmed_end.is_char_boundary(cut) && trimmed_end[cut..].eq_ignore_ascii_case(suffix))
                .then(|| (trimmed_end[..cut].trim(), *suffix))
        })
}

/// True when an extension tab title names the browser window `window_title`
/// of `app` (the gate's title check). The window's own browser suffix is
/// dropped (S9: never another browser's), both sides are trimmed and cut to
/// `max_len` characters, then compared exactly. A window of no
/// [`browser_family`] never matches.
///
/// Ruling S3: Firefox-based browsers can show the profile name as one more
/// `" — <segment>"` before their suffix, which the extension cannot read. So
/// when the window's own Firefox-based suffix was dropped, the tab title
/// also matches the rest with exactly ONE such trailing segment removed. The
/// cost is a rare collision between two tabs of one browser (the gate still
/// requires a fresh event of the same family).
pub fn tab_title_matches(app: &str, window_title: &str, tab_title: &str, max_len: usize) -> bool {
    let Some(family) = browser_family(app) else {
        return false;
    };
    let got = sanitize_title_pattern("", tab_title, max_len);
    if got.is_empty() {
        return false;
    }
    let Some((remainder, suffix)) = split_own_suffix(window_title, family) else {
        return truncate_chars(window_title.trim().to_string(), max_len) == got;
    };
    // A window titled only with the suffix is the browser itself: its brand.
    let pattern = if remainder.is_empty() {
        suffix.trim_start_matches([' ', '-', '\u{2014}']).trim()
    } else {
        remainder
    };
    if truncate_chars(pattern.to_string(), max_len) == got {
        return true;
    }
    // `remainder` is trimmed, so the segment after the last separator is
    // never blank, and `got` is not empty, so neither is a matching tab part.
    family.is_gecko()
        && remainder
            .rsplit_once(PROFILE_SEPARATOR)
            .is_some_and(|(tab, _segment)| truncate_chars(tab.trim().to_string(), max_len) == got)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_str_names_round_trip_through_browser_family() {
        use BrowserFamily::*;
        for (family, name) in [
            (Firefox, "firefox"),
            (Zen, "zen"),
            (LibreWolf, "librewolf"),
            (Waterfox, "waterfox"),
            (Floorp, "floorp"),
            (Chromium, "chromium"),
            (Chrome, "chrome"),
            (Brave, "brave"),
            (Vivaldi, "vivaldi"),
            (Edge, "edge"),
            (Opera, "opera"),
        ] {
            assert_eq!(family.as_str(), name);
            assert_eq!(browser_family(name), Some(family));
        }
    }

    #[test]
    fn recognises_browsers() {
        for n in ["chrome", "Chrome", "msedge", "firefox", "brave"] {
            assert!(is_browser(n), "{n}");
        }
    }

    #[test]
    fn recognises_macos_bundle_ids_and_maps_their_families() {
        use BrowserFamily::*;
        let rows = [
            ("com.google.Chrome", Some(Chrome)),
            ("com.google.Chrome.beta", Some(Chrome)),
            ("com.google.Chrome.canary", Some(Chrome)),
            ("org.chromium.Chromium", Some(Chromium)),
            ("com.brave.Browser", Some(Brave)),
            ("org.mozilla.firefox", Some(Firefox)),
            ("org.mozilla.firefoxdeveloperedition", Some(Firefox)),
            ("app.zen-browser.zen", Some(Zen)),
            ("com.microsoft.edgemac", Some(Edge)),
            ("com.microsoft.edgemac.Beta", Some(Edge)),
            ("com.vivaldi.Vivaldi", Some(Vivaldi)),
            ("com.operasoftware.Opera", Some(Opera)),
            // Browsers no WorkLens profile can authorise: always gated, so
            // always hidden (fail closed).
            ("com.apple.Safari", None),
            ("com.apple.SafariTechnologyPreview", None),
            ("company.thebrowser.Browser", None),
            ("company.thebrowser.dia", None),
            ("org.mozilla.nightly", None),
            ("com.kagi.kagimacOS", None),
            ("com.duckduckgo.macos.browser", None),
            ("org.torproject.torbrowser", None),
            ("net.imput.helium", None),
        ];
        for (id, family) in rows {
            assert!(is_browser(id), "{id}");
            assert_eq!(browser_family(id), family, "{id}");
        }
        for id in [
            "com.apple.finder",
            "com.microsoft.VSCode",
            "com.apple.Terminal",
        ] {
            assert!(!is_browser(id), "{id}");
        }
    }

    #[test]
    fn recognises_linux_browser_ids() {
        let families: [&[&str]; 5] = [
            &["chromium", "chromium-browser", "org.chromium.Chromium"],
            &["brave-browser", "com.brave.Browser"],
            &["firefox", "org.mozilla.firefox"],
            &["zen", "app.zen_browser.zen"],
            &["google-chrome", "Google-Chrome", " google-chrome "],
        ];
        for id in families.concat() {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn recognises_linux_and_flatpak_ids_from_the_r15_list() {
        for id in [
            "firefox-esr",
            "librewolf",
            "chromium-browser",
            "org.mozilla.firefox",
            "org.chromium.Chromium",
            "com.google.Chrome",
            "com.brave.Browser",
            "com.microsoft.Edge",
            "com.vivaldi.Vivaldi",
            "io.gitlab.librewolf-community",
            "app.zen_browser.zen",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn recognises_prefix_families() {
        for id in [
            "microsoft-edge",
            "Microsoft-edge-beta",
            "vivaldi-stable",
            "vivaldi-snapshot",
            "zen-twilight",
            "zen-alpha",
            "opera",
            "opera-beta",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn unrecognised_browser_ids_fail_closed_by_token() {
        for id in [
            "firefox-developer-edition",
            "org.mozilla.firefox_beta",
            "ungoogled-chromium",
            "com.github.Eloston.UngoogledChromium",
            "thorium-browser",
            "mullvad-browser",
            "Brave-Origin",
            "LibreWolf-Nightly",
            "msedge-dev",
            "my-zen-build",
            "com.opera.Opera",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn recognises_other_linux_browsers_beyond_r15() {
        for id in [
            "org.gnome.Epiphany",
            "epiphany",
            "org.kde.falkon",
            "net.waterfox.waterfox",
            "one.ablaze.floorp",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn single_token_browser_ids_are_listed() {
        for id in [
            "net.mullvad.MullvadBrowser",
            "mullvadbrowser",
            "palemoon",
            "seamonkey",
            "org.kde.konqueror",
            "konqueror",
            "midori",
            "ladybird",
            "cromite",
            "Palemoon",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn a_token_ending_in_browser_is_a_browser() {
        for id in [
            "betterbrowser",
            "org.example.ShinyBrowser",
            "com.example.privacybrowser-beta",
        ] {
            assert!(is_browser(id), "{id}");
        }
        // Not longer than "browser" itself, or on the deny-list: not browsers.
        for id in [
            "org.gnome.FileBrowser",
            "com.example.Filebrowser",
            "sqlitebrowser",
            "org.sqlitebrowser.sqlitebrowser",
            "dbbrowser",
        ] {
            assert!(!is_browser(id), "{id}");
        }
    }

    #[test]
    fn pwa_window_ids_are_browsers() {
        for id in [
            "crx_mjoklplbddabcmpepnokjaffbmgbkkgg",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            // PWAs of non-default Chromium-family profiles.
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_1",
            "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_2",
            "chromium-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "chromium-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_1",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg",
            "FFPWA-01HZX8Q4W8K6M2N3P4R5S6T7V8",
        ] {
            assert!(is_browser(id), "{id}");
        }
    }

    #[test]
    fn lookalike_ids_are_not_browsers() {
        for id in [
            "zenity",
            "Zenity",
            "cooperative",
            "org.example.Cooperative",
            "knowledge-base",
            "org.gnome.FileBrowser",
            "com.example.Filebrowser",
            "edgedb",
            "operator",
            "chromatic",
        ] {
            assert!(!is_browser(id), "{id}");
        }
    }

    #[test]
    fn zen_matches_as_a_whole_token_only() {
        for id in [
            "zen",
            "zen-twilight",
            "zen-browser",
            "app.zen_browser.zen",
            "Zen",
        ] {
            assert!(is_browser(id), "{id}");
        }
        assert!(!is_browser("zenity"));
    }

    #[test]
    fn does_not_treat_other_apps_as_browsers() {
        for n in [
            "Code",
            "notepad",
            "",
            "   ",
            "org.gnome.Terminal",
            "org.keepassxc.KeePassXC",
            "Slack",
            "org.gnome.Nautilus",
        ] {
            assert!(!is_browser(n), "{n:?}");
        }
    }

    #[test]
    fn every_firefox_based_browser_is_its_own_family_and_variants_map_to_their_base() {
        use BrowserFamily::*;
        let rows = [
            ("firefox", Firefox),
            ("org.mozilla.firefox", Firefox),
            ("firefox-esr", Firefox),
            ("firefox-bin", Firefox),
            ("firefoxdeveloperedition", Firefox),
            ("firefox-developer-edition", Firefox),
            ("org.mozilla.firefox_beta", Firefox),
            (" Firefox ", Firefox),
            ("zen", Zen),
            ("zen-bin", Zen),
            ("zen-twilight", Zen),
            ("app.zen_browser.zen", Zen),
            ("librewolf", LibreWolf),
            ("io.gitlab.librewolf-community", LibreWolf),
            ("waterfox", Waterfox),
            ("net.waterfox.waterfox", Waterfox),
            ("floorp", Floorp),
            ("one.ablaze.floorp", Floorp),
        ];
        for (id, family) in rows {
            assert_eq!(browser_family(id), Some(family), "{id}");
        }
        // A Zen (or other fork) profile is never a Firefox profile (S9).
        for fork in ["zen", "librewolf", "waterfox", "floorp"] {
            assert_ne!(browser_family(fork), browser_family("firefox"), "{fork}");
        }
    }

    #[test]
    fn chromium_browsers_are_each_their_own_family() {
        use BrowserFamily::*;
        let rows = [
            ("chromium", Chromium),
            ("chromium-browser", Chromium),
            ("org.chromium.Chromium", Chromium),
            ("chrome", Chrome),
            ("google-chrome", Chrome),
            ("com.google.Chrome", Chrome),
            ("google-chrome-stable", Chrome),
            ("brave", Brave),
            ("brave-browser", Brave),
            ("com.brave.Browser", Brave),
            ("vivaldi", Vivaldi),
            ("vivaldi-bin", Vivaldi),
            ("com.vivaldi.Vivaldi", Vivaldi),
            ("msedge", Edge),
            ("microsoft-edge", Edge),
            ("com.microsoft.Edge", Edge),
            ("opera", Opera),
            ("com.opera.Opera", Opera),
        ];
        for (id, family) in rows {
            assert_eq!(browser_family(id), Some(family), "{id}");
        }
        assert_ne!(browser_family("chromium"), browser_family("google-chrome"));
        assert_ne!(browser_family("brave-browser"), browser_family("chromium"));
    }

    #[test]
    fn unmapped_ambiguous_and_lookalike_ids_have_no_family() {
        for id in [
            "",
            "   ",
            "thorium-browser",
            "mullvad-browser",
            "epiphany",
            "qutebrowser",
            "com.github.Eloston.UngoogledChromium",
            // PWA windows: which browser and which profile is unknown.
            "crx_mjoklplbddabcmpepnokjaffbmgbkkgg",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            // PWAs of non-default Chromium-family profiles.
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_1",
            "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_2",
            "chromium-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "chromium-mjoklplbddabcmpepnokjaffbmgbkkgg-Profile_1",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg",
            "FFPWA-01HZX8Q4W8K6M2N3P4R5S6T7V8",
            // Two Firefox-based browsers in one id.
            "zen-firefox",
            // Whole tokens only (R17).
            "zenity",
            "edgedb",
            "operator",
            "chromatic",
            "code",
            // Two families in one id: ambiguous, fail closed.
            "chrome-firefox",
            "brave-chromium",
        ] {
            assert_eq!(browser_family(id), None, "{id:?}");
        }
    }

    #[test]
    fn strips_the_browser_suffix_from_window_titles() {
        let rows = [
            ("WhatsApp Web - Google Chrome", "WhatsApp Web"),
            (
                "Gmail - personal@gmail.com - Google Chrome",
                "Gmail - personal@gmail.com",
            ),
            ("Inbox - Microsoft Edge", "Inbox"),
            ("Reddit - Mozilla Firefox", "Reddit"),
            ("News - Brave", "News"),
            ("Docs - Vivaldi", "Docs"),
        ];
        for (title, expected) in rows {
            assert_eq!(sanitize_title_pattern("chrome", title, 80), expected);
        }
    }

    #[test]
    fn suffix_match_is_case_insensitive_and_handles_private_browsing() {
        assert_eq!(
            sanitize_title_pattern("firefox", "Page - mozilla firefox private browsing  ", 80),
            "Page"
        );
    }

    #[test]
    fn leaves_titles_of_non_browser_apps_intact() {
        assert_eq!(
            sanitize_title_pattern("WINWORD", "Quarterly report.docx - Word", 80),
            "Quarterly report.docx - Word"
        );
    }

    #[test]
    fn keeps_the_original_title_when_stripping_would_leave_nothing() {
        assert_eq!(
            sanitize_title_pattern("chrome", " - Google Chrome", 80),
            "Google Chrome"
        );
    }

    #[test]
    fn truncates_very_long_titles() {
        let title = "x".repeat(300);
        assert_eq!(
            sanitize_title_pattern("chrome", &title, 80).chars().count(),
            80
        );
    }

    // Linux window-title suffixes, one test per suffix. Sources (cited in the
    // S4 task-3 report): Firefox joins title parts with " — " and its brand is
    // "Mozilla Firefox"; Zen keeps Firefox's join and brands itself
    // "Zen Browser"; Chromium, Brave and Chrome use "$1 - <brand>".

    fn linux(app: &str, title: &str) -> String {
        sanitize_title_pattern(app, title, 80)
    }

    #[test]
    fn strips_firefox_em_dash_suffix() {
        assert_eq!(linux("firefox", "Gmail — Mozilla Firefox"), "Gmail");
    }

    #[test]
    fn strips_firefox_hyphen_suffix() {
        assert_eq!(
            linux("org.mozilla.firefox", "Gmail - Mozilla Firefox"),
            "Gmail"
        );
    }

    #[test]
    fn strips_firefox_private_em_dash_suffix() {
        assert_eq!(
            linux("firefox", "Gmail — Mozilla Firefox Private Browsing"),
            "Gmail"
        );
    }

    #[test]
    fn strips_zen_browser_em_dash_suffix() {
        assert_eq!(linux("app.zen_browser.zen", "Gmail — Zen Browser"), "Gmail");
    }

    #[test]
    fn strips_zen_em_dash_suffix() {
        assert_eq!(linux("zen", "Gmail — Zen"), "Gmail");
    }

    #[test]
    fn strips_chromium_suffix() {
        assert_eq!(linux("chromium", "Gmail - Chromium"), "Gmail");
    }

    #[test]
    fn strips_brave_suffix() {
        assert_eq!(linux("brave-browser", "Gmail - Brave"), "Gmail");
    }

    #[test]
    fn strips_google_chrome_suffix() {
        assert_eq!(linux("google-chrome", "Gmail - Google Chrome"), "Gmail");
    }

    #[test]
    fn em_dash_suffix_alone_keeps_the_brand() {
        assert_eq!(linux("firefox", " — Mozilla Firefox"), "Mozilla Firefox");
    }

    #[test]
    fn em_dash_suffix_is_not_stripped_for_non_browsers() {
        assert_eq!(linux("code", "notes — Zen"), "notes — Zen");
    }

    // Ruling S3: Firefox shows the profile name as one more " — <segment>"
    // before its suffix; the extension cannot read it.

    #[test]
    fn tab_title_matches_the_window_title_without_its_suffix() {
        assert!(tab_title_matches(
            "firefox",
            "Gmail — Mozilla Firefox",
            "Gmail",
            1024
        ));
        assert!(tab_title_matches(
            "chromium",
            "Gmail - Chromium",
            "Gmail",
            1024
        ));
        assert!(!tab_title_matches(
            "firefox",
            "Gmail — Mozilla Firefox",
            "Inbox",
            1024
        ));
        assert!(!tab_title_matches(
            "firefox",
            "Gmail — Mozilla Firefox",
            "  ",
            1024
        ));
    }

    #[test]
    fn one_extra_segment_before_a_firefox_family_suffix_matches() {
        let rows = [
            ("firefox", "Gmail — Work — Mozilla Firefox"),
            (
                "org.mozilla.firefox",
                "Gmail — Work — Mozilla Firefox Private Browsing",
            ),
            ("zen", "Gmail — Work — Zen"),
            ("app.zen_browser.zen", "Gmail — Work — Zen Browser"),
            ("librewolf", "Gmail — Client A — LibreWolf"),
            ("waterfox", "Gmail — Work — Waterfox"),
            ("floorp", "Gmail — Work — Floorp"),
            (
                "firefoxdeveloperedition",
                "Gmail — Work — Firefox Developer Edition",
            ),
        ];
        for (app, window) in rows {
            assert!(
                tab_title_matches(app, window, "Gmail", 1024),
                "{app}: {window}"
            );
        }
        // The tab title itself may contain the separator.
        assert!(tab_title_matches(
            "firefox",
            "Spec — Draft — Work — Mozilla Firefox",
            "Spec — Draft",
            1024
        ));
        // The exact window title (no profile segment) still matches.
        assert!(tab_title_matches(
            "firefox",
            "Spec — Draft — Mozilla Firefox",
            "Spec — Draft",
            1024
        ));
    }

    #[test]
    fn exactly_one_extra_segment_and_only_for_the_firefox_family() {
        // Two extra segments.
        assert!(!tab_title_matches(
            "firefox",
            "Gmail — A — B — Mozilla Firefox",
            "Gmail",
            1024
        ));
        // Not a Firefox-family suffix or app.
        assert!(!tab_title_matches(
            "chromium",
            "Gmail — Work - Chromium",
            "Gmail",
            1024
        ));
        assert!(!tab_title_matches(
            "google-chrome",
            "Gmail — Work — Mozilla Firefox",
            "Gmail",
            1024
        ));
        assert!(!tab_title_matches(
            "firefox",
            "Gmail — Work - Google Chrome",
            "Gmail",
            1024
        ));
        assert!(!tab_title_matches(
            "code",
            "Gmail — Work — Zen",
            "Gmail",
            1024
        ));
        // A plain hyphen is not the profile separator.
        assert!(!tab_title_matches(
            "firefox",
            "Gmail - Work — Mozilla Firefox",
            "Gmail",
            1024
        ));
        // An empty segment or an empty tab part is no profile segment.
        assert!(!tab_title_matches(
            "firefox",
            "Gmail —  — Mozilla Firefox",
            "Gmail",
            1024
        ));
        assert!(!tab_title_matches(
            "firefox",
            " — Work — Mozilla Firefox",
            "",
            1024
        ));
        // The tab title must equal what precedes the segment, not a prefix.
        assert!(!tab_title_matches(
            "firefox",
            "Gmail Inbox — Work — Mozilla Firefox",
            "Gmail",
            1024
        ));
    }

    #[test]
    fn only_the_windows_own_browser_suffix_is_stripped() {
        // (window app, window title): the suffix belongs to another browser.
        for (app, window) in [
            ("firefox", "Gmail — Zen"),
            ("firefox", "Gmail — Work — Zen"),
            ("firefox", "Gmail — Zen Browser"),
            ("zen", "Gmail — Mozilla Firefox"),
            ("zen", "Gmail — Work — Mozilla Firefox"),
            ("librewolf", "Gmail — Mozilla Firefox"),
            ("google-chrome", "Gmail - Brave"),
            ("brave-browser", "Gmail - Chromium"),
            ("chromium", "Gmail - Google Chrome"),
        ] {
            assert!(
                !tab_title_matches(app, window, "Gmail", 1024),
                "{app}: {window}"
            );
        }
        // Its own suffix is stripped.
        for (app, window) in [
            ("firefox", "Gmail — Mozilla Firefox"),
            ("firefox", "Gmail - Mozilla Firefox"),
            ("zen", "Gmail — Zen"),
            ("librewolf", "Gmail — LibreWolf"),
            ("google-chrome", "Gmail - Google Chrome"),
            ("com.microsoft.Edge", "Gmail - Microsoft Edge"),
            ("vivaldi-stable", "Gmail - Vivaldi"),
            ("opera", "Gmail - Opera"),
        ] {
            assert!(
                tab_title_matches(app, window, "Gmail", 1024),
                "{app}: {window}"
            );
        }
        // A window titled only with its brand matches the brand.
        assert!(tab_title_matches(
            "google-chrome",
            " - Google Chrome",
            "Google Chrome",
            1024
        ));
    }

    #[test]
    fn windows_without_a_family_never_match_a_tab_title() {
        for app in [
            "code",
            "thorium-browser",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "crx_mjoklplbddabcmpepnokjaffbmgbkkgg",
        ] {
            assert!(!tab_title_matches(app, "Gmail", "Gmail", 1024), "{app}");
        }
    }

    #[test]
    fn handles_empty_titles() {
        assert_eq!(sanitize_title_pattern("chrome", "", 80), "");
        assert_eq!(sanitize_title_pattern("chrome", "   ", 80), "");
    }

    #[test]
    fn non_ascii_after_a_pwa_prefix_never_panics_and_is_no_pwa() {
        for id in [
            format!("chrome-{}\u{e9}", "a".repeat(31)),
            format!("chromium-{}\u{e9}-Default", "a".repeat(31)),
            format!("brave-{}\u{1F600}", "b".repeat(30)),
            format!("chrome-{}\u{e9}", "a".repeat(32)),
            "chrome-\u{e9}".to_owned(),
            "brave-".to_owned(),
        ] {
            assert!(!is_pwa(&id.to_lowercase()), "{id:?}");
            // Reached from every shell focus and from pairing.
            let _ = is_browser(&id);
            let _ = browser_family(&id);
        }
        // A real PWA id followed by a non-ASCII profile is still a PWA.
        assert!(is_pwa(&format!("chrome-{}-pr\u{f6}fil", "a".repeat(32))));
        assert_eq!(
            browser_family(&format!("chrome-{}-Pr\u{f6}fil", "a".repeat(32))),
            None
        );
    }

    /// A small deterministic generator (xorshift) of edge-case UTF-8: no
    /// public function here may panic on any string.
    #[test]
    fn arbitrary_utf8_never_panics_the_title_and_family_functions() {
        const PIECES: &[&str] = &[
            "",
            "a",
            "p",
            "q",
            "-",
            "_",
            ".",
            " ",
            "\u{2014}",
            "\u{e9}",
            "\u{20ac}",
            "\u{1F600}",
            "\u{0}",
            "\n",
            "\t",
            "\u{7f}",
            "\u{200b}",
            "\u{fffd}",
            "chrome-",
            "chromium-",
            "brave-",
            "crx_",
            "FFPWA-",
            "firefox",
            "zen",
            " - Chromium",
            " \u{2014} Mozilla Firefox",
            " \u{2014} Zen",
            "-Default",
            "Profile_1",
        ];
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut inputs: Vec<String> =
            vec![String::new(), "x".repeat(100_000), "\u{e9}".repeat(50_000)];
        // A multi-byte character at every byte offset 0..=40 after each prefix.
        for prefix in ["", "chrome-", "chromium-", "brave-", "crx_", "ffpwa-"] {
            for n in 0..=40 {
                for ch in ["\u{e9}", "\u{20ac}", "\u{1F600}"] {
                    inputs.push(format!("{prefix}{}{ch}", "a".repeat(n)));
                    inputs.push(format!("{prefix}{}{ch}-Default", "p".repeat(n)));
                }
            }
        }
        for _ in 0..3_000 {
            let len = (next() % 12) as usize;
            let s: String = (0..len)
                .map(|_| PIECES[(next() % PIECES.len() as u64) as usize])
                .collect();
            inputs.push(s);
        }
        for (i, a) in inputs.iter().enumerate() {
            let b = &inputs[(i * 7 + 3) % inputs.len()];
            let _ = is_pwa(&a.to_ascii_lowercase());
            let _ = is_browser(a);
            let _ = browser_family(a);
            for max in [0, 1, 5, 64, 1024] {
                let _ = sanitize_title_pattern(a, b, max);
                let _ = tab_title_matches(a, b, a, max);
                let _ = tab_title_matches("firefox", a, b, max);
                let _ = tab_title_matches("chromium", b, a, max);
            }
        }
    }
}
