//! MISO on Tauri 2: the Tauri shell around `app::App` (all channel logic)
//! and `desktop::Desktop` (windows, tray, hotkey). See docs/RUST-PORT.md.

pub mod ai_config;
pub mod app;
pub mod calendar;
pub mod controller;
pub mod desktop;
pub mod dpapi;
pub mod error;
pub mod layout;
pub mod nlu;
pub mod oauth_config;
pub mod pet;
pub mod profile;
pub mod reminders;
#[cfg(debug_assertions)]
pub mod selftest;
pub mod settings;
pub mod store;
pub mod sync;
pub mod time;
#[cfg(windows)]
mod updates;
pub mod vault;

use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, WebviewWindow};

use app::App;
use desktop::Desktop;
use layout::Point;
use store::Store;

const BRIDGE: &str = include_str!("bridge.js");
/// Debug `--self-test` run (see selftest.rs).
static SELF_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn trusted(window: &WebviewWindow) -> bool {
    desktop::WINDOWS.contains(&window.label())
        && window.url().is_ok_and(|u| desktop::app_origin(&u))
}

/// Request/response channels (Electron `ipcMain.handle`). Async so network
/// work never runs on the UI thread.
#[tauri::command]
async fn ipc_invoke(
    window: WebviewWindow,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    if !trusted(&window) {
        return Err("Untrusted caller.".into());
    }
    if cfg!(debug_assertions) {
        eprintln!("[ipc:{}] {channel}", window.label());
    }
    let Some(app) = window.try_state::<Arc<App>>().map(|a| a.inner().clone()) else {
        return Err("MISO is still starting.".into());
    };
    app.dispatch(&channel, args)
        .await
        .map_err(|e| e.user_message())
}

/// Fire-and-forget channels (Electron `ipcMain.on`); pet window only.
#[tauri::command]
fn ipc_send(window: WebviewWindow, channel: String, args: Vec<Value>) {
    if !trusted(&window) {
        return;
    }
    if channel == "renderer-error" {
        #[cfg(debug_assertions)]
        if SELF_TEST.load(Ordering::SeqCst) {
            if let Some(m) = args
                .first()
                .and_then(Value::as_str)
                .and_then(|m| m.strip_prefix("SELFTEST "))
            {
                selftest::report(window.app_handle(), m);
                return;
            }
        }
        if cfg!(debug_assertions) {
            eprintln!(
                "[renderer:{}] {}",
                window.label(),
                args.first().and_then(Value::as_str).unwrap_or("")
            );
        }
        return;
    }
    if window.label() != pet::LABEL {
        return;
    }
    let state = window.state::<pet::PetState>();
    let flag = args.first().and_then(Value::as_bool);
    match channel.as_str() {
        "regions" => {
            if let Some(rects) = args.first().and_then(pet::parse_regions) {
                *state.regions.lock().unwrap() = rects;
            }
        }
        "dragging" => {
            if let Some(value) = flag {
                state.dragging.store(value, Ordering::Relaxed);
                if value {
                    let _ = window.set_ignore_cursor_events(false);
                }
            }
        }
        "interactive" => {
            if let Some(value) = flag {
                let _ = window.set_ignore_cursor_events(!value);
            }
        }
        "move" => {
            if let Some(app) = window.try_state::<Arc<App>>() {
                app.pet_message("move", &args);
            }
        }
        _ => {}
    }
}

/// Electron `startupFailure`: report a support code, never reset data.
fn startup_failure(handle: &AppHandle, phase: &str, code: &str, data: &std::path::Path) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    let status = serde_json::json!({
        "version": handle.package_info().version.to_string(),
        "platform": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "phase": phase,
        "code": code,
    });
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(
        data.join("startup-status.json"),
        serde_json::to_vec_pretty(&status).unwrap_or_default(),
    );
    let message = format!(
        "MISO stopped during {phase}. Support code: {code}.\n\nCheck Windows security notifications for a blocked application. If the problem continues, share startup-status.json from {}. It contains only startup diagnostics, not your keys or calendar data.\n\nYour saved data has not been reset.",
        data.display()
    );
    handle
        .dialog()
        .message(message)
        .title("MISO could not start")
        .kind(MessageDialogKind::Error)
        .show(move |_| {
            // AppHandle::exit does not carry the status to the process.
            std::process::exit(1);
        });
}

fn default_anchor(handle: &AppHandle) -> Point {
    match handle.primary_monitor() {
        Ok(Some(m)) => {
            let s = m.scale_factor();
            let a = m.work_area();
            Point {
                x: f64::from(a.position.x) / s + f64::from(a.size.width) / s - 400.0,
                y: f64::from(a.position.y) / s + f64::from(a.size.height) / s - 460.0,
            }
        }
        _ => Point { x: 800.0, y: 400.0 },
    }
}

fn setup(
    app: &mut tauri::App,
    smoke: bool,
    mock: bool,
    installed: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let paths = profile::current(&app.path().data_dir()?);
    let store = match Store::open(&paths) {
        Ok(store) => store,
        Err(e) => {
            startup_failure(&handle, "secure local storage", e.code(), &paths.data);
            return Ok(());
        }
    };
    if cfg!(debug_assertions) {
        eprintln!(
            "[store] data={} legacy={:?} migrated_from={:?}",
            paths.data.display(),
            paths.legacy,
            store.migrated_from()
        );
    }
    #[cfg(windows)]
    let migrated = store.migrated_from().is_some();
    let anchor = store
        .settings()
        .position
        .map(|p| Point { x: p.x, y: p.y })
        .unwrap_or_else(|| default_anchor(&handle));
    let desktop = Desktop::new(handle.clone(), BRIDGE, anchor, smoke);
    app.manage(desktop.clone());
    #[cfg(debug_assertions)]
    let google: Box<dyn app::Google> = if mock {
        Box::new(app::MockGoogle(Arc::new(
            calendar::mock::MockProvider::sample(),
        )))
    } else {
        Box::new(app::RealGoogle)
    };
    #[cfg(not(debug_assertions))]
    let google: Box<dyn app::Google> = {
        let _ = mock;
        Box::new(app::RealGoogle)
    };
    let core = App::new(
        store,
        desktop.clone(),
        Arc::new(nlu::transport::ReqwestTransport::default()),
        oauth_config::defaults(),
        google,
        smoke,
    );
    desktop.attach(&core);
    app.manage(core.clone());
    core.startup()?;
    #[cfg(windows)]
    if installed
        && migrated
        && let Err(error) = desktop::apply_migrated_start_at_login(core.settings().start_at_login)
    {
        log::warn!("Could not apply the saved start-at-login setting: {error}");
    }
    pet::create(&handle, BRIDGE)?;
    desktop.place(anchor.x, anchor.y);
    pet::start_cursor_sampler(handle.clone());
    // Electron `did-fail-load`: after a forced kill WebView2 can leave the
    // page unloaded with no error. Reload once, then report.
    let watchdog = handle.clone();
    let data = paths.data.clone();
    std::thread::spawn(move || {
        let ready = || {
            watchdog
                .state::<Arc<Desktop>>()
                .pet_ready
                .load(Ordering::SeqCst)
        };
        for attempt in 0..2 {
            std::thread::sleep(Duration::from_secs(20));
            if ready() {
                return;
            }
            if attempt == 0 {
                if let Some(w) = watchdog.get_webview_window(pet::LABEL) {
                    let _ = w.reload();
                }
            }
        }
        startup_failure(&watchdog, "window loading", "WINDOW_LOAD_FAILED", &data);
    });
    #[cfg(windows)]
    updates::start(&handle, installed);
    #[cfg(not(windows))]
    let _ = installed;
    desktop.tray()?;
    // A removed display can leave the cat outside every work area.
    let display = desktop.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            display.recover_if_offscreen();
        }
    });

    // Reminder timer: the engine says how long to sleep; changes wake it early.
    let engine = core.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let delay = engine.tick_engine().clamp(250, 60_000) as u64;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                _ = engine.engine_wake.notified() => {}
            }
        }
    });
    // Background refresh every `pollMinutes` (Electron `polling()`).
    let poller = core.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let minutes = u64::from(poller.settings().poll_minutes.clamp(2, 5));
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(minutes * 60)) => {
                    if !poller.smoke {
                        poller.background_refresh().await;
                    }
                }
                _ = poller.poll_reset.notified() => {}
            }
        }
    });

    if smoke {
        core.open_settings();
        core.open_setup();
    } else if !core.onboarding_complete() {
        core.open_setup();
    } else if std::env::args().any(|a| a == "--settings") {
        core.open_settings();
    }
    #[cfg(debug_assertions)]
    if SELF_TEST.load(Ordering::SeqCst) {
        selftest::start(handle.clone());
    }
    let starter = core.clone();
    tauri::async_runtime::spawn(async move {
        if !starter.settings().accounts.is_empty()
            && !starter.smoke
            && starter.initialize_google(false).await.is_err()
        {
            starter.set_status("Some accounts could not reconnect. Check account status; other calendars remain available.");
            starter.publish();
        }
    });
    Ok(())
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let smoke = cfg!(debug_assertions) && args.iter().any(|a| a == "--smoke-test");
    let mock = cfg!(debug_assertions) && args.iter().any(|a| a == "--mock-calendar");
    // The self-test signs in, so it only ever runs against the mock calendar.
    SELF_TEST.store(
        mock && args.iter().any(|a| a == "--self-test"),
        Ordering::SeqCst,
    );
    #[cfg(windows)]
    let installed = updates::installed();
    #[cfg(not(windows))]
    let installed = false;
    let autostart = tauri_plugin_autostart::Builder::new();
    // Use the same Windows Run value as Electron, so the migrated preference
    // updates the old entry in place. Isolated processes use a different value.
    #[cfg(windows)]
    let autostart = autostart.app_name(if installed {
        desktop::WINDOWS_RUN_NAME
    } else {
        "MISO Development"
    });
    let builder = tauri::Builder::default()
        // Must be registered first: a second launch only reveals the pet.
        .plugin(tauri_plugin_single_instance::init(|handle, _, _| {
            if let Some(app) = handle.try_state::<Arc<App>>() {
                app.show_pet();
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(autostart.build());
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let app = builder
        .manage(pet::PetState::default())
        .invoke_handler(tauri::generate_handler![ipc_invoke, ipc_send])
        .setup(move |app| setup(app, smoke, mock, installed))
        .build(tauri::generate_context!())
        .expect("MISO failed to start");
    app.run(|handle, event| {
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            // Hidden windows keep MISO in the tray; only Quit exits.
            if !handle
                .try_state::<Arc<Desktop>>()
                .is_some_and(|d| d.quitting.load(Ordering::SeqCst))
            {
                api.prevent_exit();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    /// The renderer never gets the plugin APIs: only event listening.
    #[test]
    fn capabilities_grant_events_only() {
        let caps: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(
            caps["permissions"],
            serde_json::json!(["core:event:default"])
        );
    }
}
