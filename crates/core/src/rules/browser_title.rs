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
/// `browser` that ends in it (except [`NOT_BROWSER_TOKENS`]) and a PWA window
/// (`crx_*`, `chrome-*-Default`, `brave-*-Default`, `FFPWA-*`) count, so an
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
    let pwa = lower.starts_with("crx_")
        || lower.starts_with("ffpwa-")
        || ((lower.starts_with("chrome-") || lower.starts_with("brave-"))
            && lower.ends_with("-default"));
    pwa || lower
        .split(|c: char| matches!(c, '.' | '-' | '_') || c.is_whitespace())
        .any(|t| {
            BROWSER_TOKENS.contains(&t)
                || (t.len() > "browser".len()
                    && t.ends_with("browser")
                    && !NOT_BROWSER_TOKENS.contains(&t))
        })
}

/// Turns a window title into a rule pattern: drops the browser's own suffix (for browsers),
/// then truncates to `max_len` characters.
pub fn sanitize_title_pattern(app: &str, title: &str, max_len: usize) -> String {
    let mut pattern = title.trim().to_string();

    if is_browser(app) {
        let trimmed_end = title.trim_end();
        for suffix in BROWSER_SUFFIXES {
            let Some(cut) = trimmed_end.len().checked_sub(suffix.len()) else {
                continue;
            };
            if !trimmed_end.is_char_boundary(cut)
                || !trimmed_end[cut..].eq_ignore_ascii_case(suffix)
            {
                continue;
            }
            let remainder = trimmed_end[..cut].trim();
            // A window titled only " - Google Chrome" is the browser itself, so match that.
            pattern = if remainder.is_empty() {
                suffix
                    .trim_start_matches([' ', '-', '\u{2014}'])
                    .trim()
                    .to_string()
            } else {
                remainder.to_string()
            };
            break;
        }
    }

    if pattern.is_empty() {
        pattern = title.trim().to_string();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_browsers() {
        for n in ["chrome", "Chrome", "msedge", "firefox", "brave"] {
            assert!(is_browser(n), "{n}");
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

    #[test]
    fn handles_empty_titles() {
        assert_eq!(sanitize_title_pattern("chrome", "", 80), "");
        assert_eq!(sanitize_title_pattern("chrome", "   ", 80), "");
    }
}
