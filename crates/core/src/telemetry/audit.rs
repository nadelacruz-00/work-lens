//! Audit lines: who changed what privacy or spending setting, never a value
//! that is a secret.

/// A user action worth an audit line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditEvent {
    /// The pairing row's id (a profile name is the user's own data and is
    /// not logged).
    ApproveProfile {
        profile_id: i64,
    },
    RevokeProfile {
        profile_id: i64,
    },
    HideApp {
        app_id: String,
    },
    UnhideApp {
        app_id: String,
    },
    /// Spilled frames were discarded: one batch (`Some`) or all (`None`);
    /// `count` is what the command reported (frames for one batch, batches
    /// for all).
    DiscardFrames {
        batch_id: Option<i64>,
        count: usize,
    },
    /// The API key changed. The value is never part of the event.
    ChangeApiKey,
    /// The model or the fallback list changed; both are carried.
    ChangeModel {
        model: String,
        fallback_models: Vec<String>,
    },
}

impl AuditEvent {
    /// The stable name written in the `audit` field.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ApproveProfile { .. } => "approve_profile",
            Self::RevokeProfile { .. } => "revoke_profile",
            Self::HideApp { .. } => "hide_app",
            Self::UnhideApp { .. } => "unhide_app",
            Self::DiscardFrames { .. } => "discard_frames",
            Self::ChangeApiKey => "change_api_key",
            Self::ChangeModel { .. } => "change_model",
        }
    }
}

/// Writes one info line for `event`.
pub fn audit(event: &AuditEvent) {
    let kind = event.kind();
    match event {
        AuditEvent::ApproveProfile { profile_id } | AuditEvent::RevokeProfile { profile_id } => {
            tracing::info!(target: "worklens::audit", audit = kind, profile_id = *profile_id, "audit");
        }
        AuditEvent::HideApp { app_id } | AuditEvent::UnhideApp { app_id } => {
            tracing::info!(target: "worklens::audit", audit = kind, app_id = %app_id, "audit");
        }
        AuditEvent::DiscardFrames { batch_id, count } => {
            tracing::info!(target: "worklens::audit", audit = kind, batch_id = ?batch_id, count = *count, "audit");
        }
        AuditEvent::ChangeApiKey => {
            tracing::info!(target: "worklens::audit", audit = kind, "audit");
        }
        AuditEvent::ChangeModel {
            model,
            fallback_models,
        } => {
            let fallbacks = fallback_models.join(",");
            tracing::info!(target: "worklens::audit", audit = kind, model = %model, fallback_models = %fallbacks, "audit");
        }
    }
}
