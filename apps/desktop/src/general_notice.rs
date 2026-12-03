//! Background turn attention belongs to the local dashboard window.
use crate::storage::chat::ChatStore;
use kagent_core::{agent::research_loop::StopReason, chat::ChatTurn};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, UserAttentionType, WebviewWindow};

const SECTION: &str = "background_turn_attention";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    completed: bool,
    failed: bool,
}

#[tauri::command]
pub(crate) async fn get_general_notice_settings(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
) -> Result<Settings, String> {
    if window.label() != "main" {
        return Err("请从主窗口读取提醒设置。".into());
    }
    store.read_research_setting(SECTION).await
}

#[tauri::command]
pub(crate) async fn save_general_notice_settings(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
    settings: Settings,
) -> Result<Settings, String> {
    if window.label() != "main" {
        return Err("请从主窗口保存提醒设置。".into());
    }
    store.write_research_setting(SECTION, settings).await?;
    if !settings.completed && !settings.failed {
        let _ = window.request_user_attention(None);
    }
    Ok(settings)
}

fn should_alert(
    settings: Settings,
    stop: Result<Option<StopReason>, ()>,
    focused: bool,
    minimized: bool,
) -> bool {
    if focused && !minimized {
        return false;
    }
    match stop {
        Ok(Some(StopReason::UserStopped)) => false,
        Err(()) | Ok(Some(StopReason::ToolError | StopReason::ModelError)) => settings.failed,
        Ok(_) => settings.completed,
    }
}

pub(crate) async fn turn_finished(
    app: &AppHandle,
    store: &ChatStore,
    result: &Result<ChatTurn, String>,
) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Ok(settings) = store.read_research_setting::<Settings>(SECTION).await else {
        return;
    };
    if !settings.completed && !settings.failed {
        return;
    }
    let (Ok(focused), Ok(minimized)) = (window.is_focused(), window.is_minimized()) else {
        return;
    };
    let stop = result
        .as_ref()
        .map(|turn| turn.agent_run.map(|run| run.stop_reason))
        .map_err(|_| ());
    if should_alert(settings, stop, focused, minimized) {
        let _ = window.request_user_attention(Some(UserAttentionType::Informational));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_completion_and_failure_are_independent_and_manual_stop_is_quiet() {
        let complete = Settings {
            completed: true,
            failed: false,
        };
        let failure = Settings {
            completed: false,
            failed: true,
        };
        for background in [(false, false), (false, true), (true, true)] {
            let (focus, minimized) = background;
            assert!(should_alert(complete, Ok(None), focus, minimized));
            assert!(!should_alert(
                failure,
                Ok(Some(StopReason::Completed)),
                focus,
                minimized
            ));
            for error in [
                Err(()),
                Ok(Some(StopReason::ToolError)),
                Ok(Some(StopReason::ModelError)),
            ] {
                assert!(should_alert(failure, error, focus, minimized));
                assert!(!should_alert(complete, error, focus, minimized));
            }
            for settings in [complete, failure] {
                assert!(!should_alert(
                    settings,
                    Ok(Some(StopReason::UserStopped)),
                    focus,
                    minimized
                ));
            }
        }
        assert!(!should_alert(complete, Ok(None), true, false));
        assert!(!should_alert(failure, Err(()), true, false));
        assert!(!should_alert(Settings::default(), Ok(None), false, true));
    }

    #[tokio::test]
    async fn switches_default_to_off_and_survive_store_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let original = ChatStore::new(directory.path().into());
        assert_eq!(
            original
                .read_research_setting::<Settings>(SECTION)
                .await
                .unwrap(),
            Settings::default()
        );
        let settings = Settings {
            completed: false,
            failed: true,
        };
        original
            .write_research_setting(SECTION, settings)
            .await
            .unwrap();
        let reopened = ChatStore::new(directory.path().into());
        assert_eq!(
            reopened
                .read_research_setting::<Settings>(SECTION)
                .await
                .unwrap(),
            settings
        );
    }
}
