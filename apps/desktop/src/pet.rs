//! A packaged, display-only companion. The renderer receives a fixed state name.
pub(crate) mod atlas;
use crate::storage::{chat::ChatStore, research_settings};
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

const LABEL: &str = "desktop-pet";
const SECTION: &str = "desktop_pet";
const RESULT_DURATION: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    fn logical(self) -> (u32, u32) {
        match self {
            Self::Small => (82, 90),
            Self::Medium => (115, 126),
            Self::Large => (148, 162),
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    enabled: bool,
    corner: Corner,
    size: Size,
    skin: atlas::Skin,
}

#[derive(Serialize)]
pub(crate) struct View {
    #[serde(flatten)]
    settings: Settings,
    visible: bool,
    error: Option<String>,
    atlas_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Idle,
    Working,
    Done,
    Failed,
}

impl Phase {
    fn script(self) -> &'static str {
        match self {
            Self::Idle => "window.OmicPet?.show('idle')",
            Self::Working => "window.OmicPet?.show('working')",
            Self::Done => "window.OmicPet?.show('done')",
            Self::Failed => "window.OmicPet?.show('failed')",
        }
    }
}

#[derive(Default)]
struct Activity {
    active: usize,
    failed: bool,
    last: Option<(Phase, Instant)>,
}

impl Activity {
    fn start(&mut self) {
        if self.active == 0 {
            self.failed = false;
            self.last = None;
        }
        self.active += 1;
    }
    fn end(&mut self, success: Option<bool>) {
        self.active = self.active.saturating_sub(1);
        self.failed |= success == Some(false);
        if self.active == 0 {
            let phase = if self.failed {
                Phase::Failed
            } else if success == Some(true) {
                Phase::Done
            } else {
                Phase::Idle
            };
            self.last = Some((phase, Instant::now()));
        }
    }
    fn phase(&self) -> Phase {
        if self.active > 0 {
            return Phase::Working;
        }
        self.last
            .filter(|(_, t)| t.elapsed() < RESULT_DURATION)
            .map(|(phase, _)| phase)
            .unwrap_or(Phase::Idle)
    }
}

#[derive(Default)]
pub(crate) struct PetHost {
    changes: tokio::sync::Mutex<()>,
    activity: Mutex<Activity>,
    last_error: Mutex<Option<String>>,
    closing: AtomicBool,
}

fn update_window(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_none() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(LABEL) {
            let phase = handle.state::<PetHost>().activity.lock().unwrap().phase();
            let _ = window.eval(phase.script());
        }
    });
}

pub(crate) struct Turn {
    app: AppHandle,
    active: bool,
}

impl Turn {
    pub(crate) fn start(app: &AppHandle) -> Self {
        app.state::<PetHost>().activity.lock().unwrap().start();
        update_window(app);
        Self {
            app: app.clone(),
            active: true,
        }
    }
    fn end(&mut self, result: Option<bool>) {
        if self.active {
            self.active = false;
            self.app
                .state::<PetHost>()
                .activity
                .lock()
                .unwrap()
                .end(result);
            update_window(&self.app);
        }
    }
    pub(crate) fn finish(mut self, success: bool) {
        self.end(Some(success));
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.end(None);
    }
}

fn geometry(
    corner: Corner,
    size: Size,
    area: (i32, i32, u32, u32),
    scale: f64,
) -> ((i32, i32), (u32, u32)) {
    let (x, y, w, h) = area;
    let (lw, lh) = size.logical();
    let px = |value: u32| (f64::from(value) * scale).round() as u32;
    let (pw, ph) = (px(lw).min(w), px(lh).min(h));
    let offset = |available: u32, item: u32, far: bool| {
        let free = available.saturating_sub(item);
        let margin = px(14).min(free / 2);
        if far {
            free - margin
        } else {
            margin
        }
    };
    let dx = offset(
        w,
        pw,
        matches!(corner, Corner::TopRight | Corner::BottomRight),
    );
    let dy = offset(
        h,
        ph,
        matches!(corner, Corner::BottomLeft | Corner::BottomRight),
    );
    (
        (x.saturating_add_unsigned(dx), y.saturating_add_unsigned(dy)),
        (pw, ph),
    )
}

fn pet_page(url: &reqwest::Url) -> bool {
    url.path() == "/pet.html"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            (url.scheme(), url.host_str()),
            ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
        )
}

async fn apply(app: &AppHandle, settings: Settings) -> Result<(), String> {
    if !settings.enabled {
        if let Some(window) = app.get_webview_window(LABEL) {
            window.destroy().map_err(|_| "无法关闭桌面宠物窗口。")?;
            // Window destruction is delivered through the native event loop.
            for _ in 0..50 {
                if app.get_webview_window(LABEL).is_none() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            return Err("桌面宠物窗口正在关闭，请稍后重试。".into());
        }
        return Ok(());
    }
    if app.state::<PetHost>().closing.load(Ordering::Acquire) {
        return Err("主窗口已经关闭。".into());
    }
    let main = app.get_webview_window("main").ok_or("主窗口不可用。")?;
    let monitor = main
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| main.primary_monitor().ok().flatten())
        .ok_or("无法定位桌面显示器。")?;
    let work = monitor.work_area();
    let ((x, y), (w, h)) = geometry(
        settings.corner,
        settings.size,
        (
            work.position.x,
            work.position.y,
            work.size.width,
            work.size.height,
        ),
        monitor.scale_factor(),
    );
    let window = if let Some(window) = app.get_webview_window(LABEL) {
        window
    } else {
        let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("pet.html".into()))
            .title("OmicFlow · 桌面宠物")
            .visible(false)
            .focused(false)
            .focusable(false)
            .resizable(false)
            .decorations(false)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .disable_drag_drop_handler()
            .on_navigation(pet_page)
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_page_load(|window, event| {
                if matches!(event.event(), tauri::webview::PageLoadEvent::Finished) {
                    update_window(window.app_handle());
                }
            });
        #[cfg(not(target_os = "macos"))]
        let builder = builder.transparent(true);
        builder.build().map_err(|_| "无法创建桌面宠物窗口。")?
    };
    window
        .set_size(PhysicalSize::new(w, h))
        .and_then(|_| window.set_position(PhysicalPosition::new(x, y)))
        .and_then(|_| window.set_ignore_cursor_events(true))
        .and_then(|_| window.show())
        .map_err(|_| "无法显示或定位桌面宠物。")?;
    update_window(app);
    Ok(())
}

async fn load(store: &ChatStore) -> Result<Settings, String> {
    store
        .run(|conn| research_settings::read(&conn, SECTION))
        .await
}

async fn view(app: &AppHandle, settings: Settings, store: &ChatStore) -> Result<View, String> {
    let atlas_name = store.run(|conn| atlas::name(&conn)).await?;
    Ok(View {
        settings,
        visible: app
            .get_webview_window(LABEL)
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(false),
        error: app.state::<PetHost>().last_error.lock().unwrap().clone(),
        atlas_name,
    })
}

#[tauri::command]
pub(crate) async fn get_pet_settings(
    window: WebviewWindow,
    store: tauri::State<'_, ChatStore>,
) -> Result<View, String> {
    if window.label() != "main" {
        return Err("请在主窗口中操作。".into());
    }
    let state = window.state::<PetHost>();
    let _guard = state.changes.lock().await;
    view(window.app_handle(), load(&store).await?, &store).await
}

#[tauri::command]
pub(crate) async fn save_pet_settings(
    settings: Settings,
    window: WebviewWindow,
    store: tauri::State<'_, ChatStore>,
) -> Result<View, String> {
    if window.label() != "main" {
        return Err("请在主窗口中操作。".into());
    }
    let app = window.app_handle();
    let host = app.state::<PetHost>();
    let _guard = host.changes.lock().await;
    let previous = load(&store).await?;
    let result = async {
        if settings.skin == atlas::Skin::Imported && settings.enabled {
            store
                .run(|conn| atlas::verified_data(&conn).map(|_| ()))
                .await?;
        }
        apply(app, settings).await?;
        store
            .run(move |conn| research_settings::write(&conn, SECTION, &settings))
            .await
    }
    .await;
    if let Err(error) = result {
        let _ = apply(app, previous).await;
        *host.last_error.lock().unwrap() = Some(error.clone());
        return Err(error);
    }
    *host.last_error.lock().unwrap() = None;
    if settings.enabled && (settings.skin != previous.skin || !previous.enabled) {
        atlas::refresh(app);
    }
    view(app, settings, &store).await
}

pub(crate) fn restore(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let host = app.state::<PetHost>();
        let _guard = host.changes.lock().await;
        let result = match load(&app.state::<ChatStore>()).await {
            Ok(settings) => apply(&app, settings).await,
            Err(error) => Err(error),
        };
        *host.last_error.lock().unwrap() = result.err();
    });
}

pub(crate) fn main_closed(app: &AppHandle) {
    app.state::<PetHost>()
        .closing
        .store(true, Ordering::Release);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let host = handle.state::<PetHost>();
        let _guard = host.changes.lock().await;
        if let Some(window) = handle.get_webview_window(LABEL) {
            let _ = window.destroy();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_turns_settle_after_all_requests_and_forget_the_result() {
        let mut activity = Activity::default();
        assert_eq!(activity.phase(), Phase::Idle);
        activity.start();
        activity.start();
        activity.end(Some(false));
        assert_eq!(activity.phase(), Phase::Working);
        activity.end(Some(true));
        assert_eq!(activity.phase(), Phase::Failed);
        activity.last = Some((Phase::Failed, Instant::now() - RESULT_DURATION));
        assert_eq!(activity.phase(), Phase::Idle);
        activity.start();
        activity.end(Some(true));
        assert_eq!(activity.phase(), Phase::Done);
        activity.start();
        activity.end(None);
        assert_eq!(activity.phase(), Phase::Idle);
    }
    #[test]
    fn corner_position_uses_work_area_negative_coordinates_and_display_scale() {
        let area = (-1920, 0, 1920, 1000);
        assert_eq!(
            geometry(Corner::TopLeft, Size::Small, area, 1.0),
            ((-1906, 14), (82, 90))
        );
        assert_eq!(
            geometry(Corner::BottomRight, Size::Medium, area, 2.0),
            ((-258, 720), (230, 252))
        );
        assert_eq!(
            geometry(Corner::BottomLeft, Size::Large, (10, 20, 80, 60), 1.0),
            ((10, 20), (80, 60))
        );
    }
    #[test]
    fn renderer_can_navigate_only_to_the_packaged_companion() {
        for url in [
            "tauri://localhost/pet.html",
            "http://tauri.localhost/pet.html",
        ] {
            assert!(pet_page(&url.parse().unwrap()));
        }
        for url in [
            "http://tauri.localhost/index.html",
            "https://elsewhere.test/pet.html",
            "http://tauri.localhost:8080/pet.html",
            "http://user@tauri.localhost/pet.html",
            "http://tauri.localhost/pet.html?x=1",
            "file:///pet.html",
        ] {
            assert!(!pet_page(&url.parse().unwrap()));
        }
    }
}
