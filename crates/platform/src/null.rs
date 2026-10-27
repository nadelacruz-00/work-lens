//! The null platform: used on targets without a backend yet.

use crate::Capabilities;

/// A platform that can do nothing. The UI shows the Degraded state.
#[derive(Debug, Default)]
pub struct NullPlatform;

impl NullPlatform {
    /// Capabilities of the null platform.
    pub fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_platform_reports_no_capabilities() {
        let caps = NullPlatform.capabilities();
        assert_eq!(
            caps,
            Capabilities {
                focus: false,
                capture: false,
                picker: false
            }
        );
    }
}
