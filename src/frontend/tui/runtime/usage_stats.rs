use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::observability::usage::{UsageReport, usage_report};

impl TuiRuntime {
    pub(super) fn show_usage_stats_dialog(&mut self) -> Result<Option<SubmittedCommand>> {
        if self.usage_stats_rx.is_some() {
            return Ok(Some(SubmittedCommand::LocalOnly));
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.usage_stats_rx = Some(rx);
        let sessions_dir = self.manager.sessions_dir().to_owned();
        let workspace = self.workspace_key.clone();
        std::thread::spawn(move || {
            let _ = tx.send(load_usage_report(&sessions_dir, workspace));
        });
        self.state
            .show_toast(self.state.t("usage.loading"), ToastKind::Info);
        Ok(Some(SubmittedCommand::LocalOnly))
    }

    pub(super) fn poll_usage_stats(&mut self) {
        let Some(rx) = self.usage_stats_rx.as_mut() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::error::TryRecvError::Empty) => return,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(self.state.t("usage.worker_stopped")))
            }
        };
        self.usage_stats_rx = None;
        match result {
            Ok(view) => {
                let mut dialog = DialogState::new(
                    DialogKind::UsageStats,
                    self.state.t("usage.title"),
                    None,
                    Vec::new(),
                );
                dialog.session_scope = SessionPickerScope::All;
                dialog.usage_stats = Some(Box::new(view));
                self.state.open_dialog(dialog);
            }
            Err(error) => self.state.show_toast(
                self.state
                    .t_fmt("usage.failed", &[("error", &format!("{error:#}"))]),
                ToastKind::Error,
            ),
        }
    }

    pub(super) fn toggle_usage_stats_scope(&mut self) {
        if let Some(dialog) = self.state.dialog_mut().filter(|dialog| {
            dialog.kind == DialogKind::UsageStats
                && dialog
                    .usage_stats
                    .as_ref()
                    .is_some_and(|view| view.workspace.is_some())
        }) {
            dialog.session_scope = dialog.session_scope.toggled();
        }
    }
}

fn load_usage_report(sessions_dir: &Path, workspace: Option<String>) -> Result<UsageReport> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    usage_report(
        sessions_dir,
        workspace,
        local_utc_offset_minutes(now_ms)?,
        now_ms,
    )
}

#[cfg(unix)]
fn local_utc_offset_minutes(now_ms: u128) -> Result<i32> {
    let time = (now_ms / 1000) as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: localtime_r only reads `time` and writes the caller-owned `tm`.
    let result = unsafe { libc::localtime_r(&time, tm.as_mut_ptr()) };
    if result.is_null() {
        anyhow::bail!("failed to read the local time zone");
    }
    // SAFETY: a non-null result means `tm` was fully written.
    let tm = unsafe { tm.assume_init() };
    Ok((tm.tm_gmtoff / 60) as i32)
}

#[cfg(windows)]
fn local_utc_offset_minutes(_now_ms: u128) -> Result<i32> {
    use windows_sys::Win32::System::Time::{
        GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
    };
    const TIME_ZONE_ID_STANDARD: u32 = 1;
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    // SAFETY: TIME_ZONE_INFORMATION is plain data and the call writes into it.
    let mut info: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let zone = unsafe { GetTimeZoneInformation(&mut info) };
    let bias = match zone {
        TIME_ZONE_ID_INVALID => anyhow::bail!("failed to read the local time zone"),
        TIME_ZONE_ID_STANDARD => info.Bias + info.StandardBias,
        TIME_ZONE_ID_DAYLIGHT => info.Bias + info.DaylightBias,
        _ => info.Bias,
    };
    Ok(-bias)
}
