//! The remote audit log's viewer commands: read only, they take a session number and never a path.

use crate::state::AppState;
use ide_command::desktop_command;
use ide_remote::audit::{self, SessionSummary, VerifyReport};
use serde::Serialize;
use specta::Type;
use tauri::State;

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditStatus {
    /// Whether a remote session started now would be recorded.
    pub enabled_now: bool,
    pub folder: String,
}

/// The recorded sessions, oldest first.
#[desktop_command(trust = always)]
#[tauri::command(async)]
#[specta::specta]
pub fn remote_audit_sessions(state: State<'_, AppState>) -> Vec<SessionSummary> {
    audit::list_sessions(&state.remote_dev.audit_dir(&state.host.data_dir))
}

/// The latest records of session `session`, one JSON text each.
#[desktop_command(trust = always)]
#[tauri::command(async)]
#[specta::specta]
pub fn remote_audit_records(state: State<'_, AppState>, session: u32) -> Vec<String> {
    audit::read_records(&state.remote_dev.audit_dir(&state.host.data_dir), session)
}

/// Checks one session, or all of them with their numbering and links.
#[desktop_command(trust = always)]
#[tauri::command(async)]
#[specta::specta]
pub fn remote_audit_verify(state: State<'_, AppState>, session: Option<u32>) -> Vec<VerifyReport> {
    let reports = audit::verify_dir(&state.remote_dev.audit_dir(&state.host.data_dir));
    match session {
        Some(n) => reports.into_iter().filter(|r| r.session == n).collect(),
        None => reports,
    }
}

#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn remote_audit_status(state: State<'_, AppState>) -> RemoteAuditStatus {
    RemoteAuditStatus {
        enabled_now: state.host.global_settings.layer(ide_workspace::settings::SettingsScope::Global).remote_audit_log,
        folder: state.remote_dev.audit_dir(&state.host.data_dir).path().to_string_lossy().into_owned(),
    }
}

ide_command::desktop_domain!(remote_audit_records, remote_audit_sessions, remote_audit_status, remote_audit_verify);
