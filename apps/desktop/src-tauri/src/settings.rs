//! The live app settings, shared by the capturer and the batch sender.

use std::sync::{Arc, PoisonError, RwLock};

use worklens_core::settings::AppSettings;

/// A shared, replaceable copy of the user's settings. Readers take a
/// snapshot per use, so a change applies to the next capture or send.
#[derive(Clone)]
pub struct SettingsHandle(Arc<RwLock<AppSettings>>);

impl SettingsHandle {
    pub fn new(s: AppSettings) -> Self {
        Self(Arc::new(RwLock::new(s)))
    }

    /// A copy of the current settings.
    pub fn get(&self) -> AppSettings {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes `s` the current settings.
    pub fn replace(&self, s: AppSettings) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_is_seen_by_every_clone() {
        let a = SettingsHandle::new(AppSettings::default());
        let b = a.clone();
        let s = AppSettings {
            capture_scale_percent: 33,
            ..AppSettings::default()
        };
        a.replace(s.clone());
        assert_eq!(b.get(), s);
    }
}
