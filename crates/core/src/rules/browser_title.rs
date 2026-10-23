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
];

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

/// True when `app` (process name or app id, case-insensitive, trimmed) is a known browser.
pub fn is_browser(app: &str) -> bool {
    let app = app.trim();
    !app.is_empty() && BROWSER_APPS.iter().any(|b| b.eq_ignore_ascii_case(app))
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
    fn does_not_treat_other_apps_as_browsers() {
        for n in ["Code", "notepad", "", "   "] {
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
