//! Tauri implementation of `app::Effects`: windows, tray, hotkey,
//! notifications and start at login (index.ts window helpers).

use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

use crate::app::{App, Effects};
use crate::error::{Failure, Result};
use crate::layout::{Area, Point, pet_placement, shortcut_text, workflow_placement};
use crate::pet;

pub const SETUP: &str = "setup";
pub const SETTINGS: &str = "settings";
pub const WINDOWS: [&str; 3] = [pet::LABEL, SETUP, SETTINGS];
const LINKS: [(&str, &str, &str); 3] = [
    ("website", "MISO website", "https://miso.abirmahanta.in/"),
    (
        "privacy",
        "Privacy policy",
        "https://miso.abirmahanta.in/privacy-policy",
    ),
    (
        "terms",
        "Terms of service",
        "https://miso.abirmahanta.in/terms-of-service",
    ),
];

pub struct Desktop {
    handle: AppHandle,
    bridge: &'static str,
    app: OnceLock<Weak<App>>,
    anchor: Mutex<Point>,
    workflow_home: Mutex<Option<Point>>,
    hotkey: Mutex<String>,
    tray: Mutex<Option<TrayIcon>>,
    /// The setup window exists or is being created.
    setup_exists: AtomicBool,
    pub pet_ready: AtomicBool,
    pub quitting: AtomicBool,
    position_generation: AtomicU64,
    smoke: bool,
}

#[cfg(windows)]
pub const WINDOWS_RUN_NAME: &str = "dev.butler.desktop";

#[cfg(windows)]
pub fn apply_migrated_start_at_login(enabled: bool) -> std::io::Result<()> {
    use std::{ffi::OsString, io::ErrorKind};
    use winreg::{RegKey, enums::*};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let (key, _) = hkcu.create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
        let mut command = OsString::from("\"");
        command.push(std::env::current_exe()?);
        command.push("\"");
        // Windows keeps the user's Startup Apps override under the same name.
        key.set_value(WINDOWS_RUN_NAME, &command)
    } else {
        match hkcu
            .open_subkey_with_flags(RUN, KEY_SET_VALUE)
            .and_then(|key| key.delete_value(WINDOWS_RUN_NAME))
        {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// Only the app's own pages may navigate or call commands.
pub fn app_origin(url: &url::Url) -> bool {
    matches!(
        (url.scheme(), url.host_str()),
        ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost"))
    )
}

impl Desktop {
    pub fn new(handle: AppHandle, bridge: &'static str, anchor: Point, smoke: bool) -> Arc<Self> {
        Arc::new(Desktop {
            handle,
            bridge,
            app: OnceLock::new(),
            anchor: Mutex::new(anchor),
            workflow_home: Mutex::new(None),
            hotkey: Mutex::new(String::new()),
            tray: Mutex::new(None),
            setup_exists: AtomicBool::new(false),
            pet_ready: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            position_generation: AtomicU64::new(0),
            smoke,
        })
    }

    pub fn attach(&self, app: &Arc<App>) {
        let _ = self.app.set(Arc::downgrade(app));
    }

    fn app(&self) -> Option<Arc<App>> {
        self.app.get().and_then(Weak::upgrade)
    }

    fn window(&self, label: &str) -> Option<WebviewWindow> {
        self.handle.get_webview_window(label)
    }

    fn visible(&self, label: &str) -> bool {
        self.window(label)
            .is_some_and(|w| w.is_visible().unwrap_or(false))
    }

    fn send(&self, label: &str, event: &str, payload: impl serde::Serialize + Clone) {
        if self.window(label).is_some() {
            let _ = self
                .handle
                .emit_to(EventTarget::webview_window(label), event, payload);
        }
    }

    pub fn anchor(&self) -> Point {
        *self.anchor.lock().unwrap()
    }

    /// The logical work area and scale of the display nearest a point.
    fn work_area(&self, p: Point) -> (Area, f64) {
        let monitors = self.handle.available_monitors().unwrap_or_default();
        let distance = |a: &Area| {
            let dx = (a.x - p.x).max(0.0).max(p.x - (a.x + a.width));
            let dy = (a.y - p.y).max(0.0).max(p.y - (a.y + a.height));
            dx * dx + dy * dy
        };
        monitors
            .iter()
            .map(|m| {
                let scale = m.scale_factor();
                let r = m.work_area();
                (
                    Area {
                        x: f64::from(r.position.x) / scale,
                        y: f64::from(r.position.y) / scale,
                        width: f64::from(r.size.width) / scale,
                        height: f64::from(r.size.height) / scale,
                    },
                    scale,
                )
            })
            .min_by(|(a, _), (b, _)| distance(a).total_cmp(&distance(b)))
            .unwrap_or((
                Area {
                    x: 0.0,
                    y: 0.0,
                    width: 1280.0,
                    height: 720.0,
                },
                1.0,
            ))
    }

    /// `placePet`: clamp the cat to its display, move the window, announce the layout.
    pub fn place(&self, x: f64, y: f64) {
        let (area, scale) = self.work_area(Point { x, y });
        let placed = pet_placement(x, y, area);
        *self.anchor.lock().unwrap() = placed.anchor;
        if let Some(app) = self.app() {
            *app.pet_layout.lock().unwrap() = Some(placed.layout.clone());
        }
        if let Some(w) = self.window(pet::LABEL) {
            // The window may still be using the previous monitor's DPI.
            let position = LogicalPosition::new(placed.window.x, placed.window.y);
            let _ = w.set_position(position.to_physical::<i32>(scale));
        }
        self.send(pet::LABEL, "pet-layout", placed.layout);
    }

    /// Electron `recoverPetPlacement` when the cat's display went away.
    pub fn recover_if_offscreen(&self) {
        let a = self.anchor();
        let (area, _) = self.work_area(a);
        let inside = a.x >= area.x
            && a.x <= area.x + area.width
            && a.y >= area.y
            && a.y <= area.y + area.height;
        if !inside && self.workflow_home.lock().unwrap().is_none() {
            self.close_popup();
            self.place(a.x, a.y);
            if let Some(app) = self.app() {
                app.publish();
            }
        }
    }

    /// Save the anchor 150 ms after the last move (Electron `positionTimer`).
    pub fn save_position_later(&self) {
        let generation = self.position_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let weak = self.app.get().cloned();
        let handle = self.handle.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let desktop = handle.state::<Arc<Desktop>>();
            if desktop.position_generation.load(Ordering::SeqCst) != generation
                || desktop.workflow_home.lock().unwrap().is_some()
            {
                return;
            }
            let anchor = desktop.anchor();
            if let Some(app) = weak.and_then(|w| w.upgrade()) {
                app.save_position(anchor.x, anchor.y);
            }
        });
    }

    /// `closePetPopup`.
    pub fn close_popup(&self) {
        let home = self.workflow_home.lock().unwrap().take();
        if let Some(home) = home {
            if let Some(w) = self.window(pet::LABEL) {
                let _ = w.set_size(LogicalSize::new(pet::WIDTH, pet::HEIGHT));
            }
            self.place(home.x, home.y);
        }
        self.send(pet::LABEL, "close-popup", ());
    }

    fn panel(&self, label: &str, title: &str, size: (f64, f64), min: (f64, f64), visible: bool) {
        let handle = self.handle.clone();
        let (label, title, bridge) = (label.to_string(), title.to_string(), self.bridge);
        // Building a webview from the event loop thread can deadlock on Windows.
        std::thread::spawn(move || {
            let url = WebviewUrl::App(format!("renderer/index.html?view={label}").into());
            let built = WebviewWindowBuilder::new(&handle, &label, url)
                .title(&title)
                .inner_size(size.0, size.1)
                .min_inner_size(min.0, min.1)
                .resizable(true)
                .visible(visible)
                .devtools(cfg!(debug_assertions))
                .initialization_script(bridge)
                .on_navigation(app_origin)
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Finished {
                        if let Some(app) = webview.app_handle().try_state::<Arc<App>>() {
                            app.publish();
                        }
                    }
                })
                .build();
            match built {
                Ok(w) => {
                    let _ = w.set_focus();
                    let h = handle.clone();
                    let name = label.clone();
                    w.on_window_event(move |event| match event {
                        tauri::WindowEvent::Destroyed => closed(&h, &name),
                        tauri::WindowEvent::Focused(true) => {
                            h.state::<Arc<Desktop>>().close_popup();
                            if let Some(app) = h.try_state::<Arc<App>>() {
                                app.publish();
                            }
                        }
                        _ => {}
                    });
                }
                Err(e) => {
                    if cfg!(debug_assertions) {
                        eprintln!("[window:{label}] {e}");
                    }
                    if label == SETUP {
                        handle
                            .state::<Arc<Desktop>>()
                            .setup_exists
                            .store(false, Ordering::SeqCst);
                    }
                }
            }
        });
    }

    fn show_window(&self, label: &str) {
        if let Some(w) = self.window(label) {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }

    /// Hotkey action (`openQuickAdd`).
    fn quick_add(&self) {
        let Some(app) = self.app() else { return };
        if self.panels_visible() {
            let label = if self.visible(SETUP) { SETUP } else { SETTINGS };
            self.show_window(label);
            return;
        }
        if !app.onboarding_complete() {
            app.open_setup();
            return;
        }
        if let Some(w) = self.window(pet::LABEL) {
            let _ = w.show();
            let _ = w.set_focus();
            let _ = w.set_ignore_cursor_events(false);
        }
        self.send(pet::LABEL, "quick-add", ());
    }

    pub fn tray(&self) -> tauri::Result<()> {
        let icon =
            tauri::image::Image::from_bytes(include_bytes!("../../src/assets/branding/tray.png"))?;
        let tray = TrayIconBuilder::with_id("miso")
            .icon(icon)
            .tooltip("MISO - Your Little Butler")
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    if let Some(app) = tray.app_handle().try_state::<Arc<App>>() {
                        app.show_pet();
                    }
                }
            })
            .on_menu_event(|handle, event| menu_event(handle, event.id().as_ref()))
            .build(&self.handle)?;
        *self.tray.lock().unwrap() = Some(tray);
        self.refresh_tray();
        Ok(())
    }

    fn menu(&self) -> tauri::Result<Menu<tauri::Wry>> {
        let h = &self.handle;
        let paused = self.app().map(|a| a.settings().paused).unwrap_or(false);
        let toggle = if self.visible(pet::LABEL) {
            "Hide MISO"
        } else {
            "Show MISO"
        };
        let menu = Menu::with_items(
            h,
            &[
                &MenuItem::with_id(h, "toggle", toggle, true, None::<&str>)?,
                &MenuItem::with_id(h, "setup", "Setup / credentials", true, None::<&str>)?,
                &MenuItem::with_id(h, "settings", "Settings", true, None::<&str>)?,
                &CheckMenuItem::with_id(h, "pause", "Pause reminders", true, paused, None::<&str>)?,
                &PredefinedMenuItem::separator(h)?,
            ],
        )?;
        for (id, label, _) in LINKS {
            menu.append(&MenuItem::with_id(h, id, label, true, None::<&str>)?)?;
        }
        #[cfg(windows)]
        if h.try_state::<crate::updates::Updates>().is_some() {
            menu.append(&MenuItem::with_id(
                h,
                "check-updates",
                "Check for updates…",
                true,
                None::<&str>,
            )?)?;
        }
        menu.append(&PredefinedMenuItem::separator(h)?)?;
        menu.append(&MenuItem::with_id(
            h,
            "quit",
            "Quit MISO",
            true,
            None::<&str>,
        )?)?;
        Ok(menu)
    }

    pub fn quit(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        let _ = self.handle.global_shortcut().unregister_all();
        if let Some(app) = self.app() {
            if self.window(pet::LABEL).is_some() {
                let a = self.anchor();
                app.save_position(a.x, a.y);
            }
            app.shutdown();
        }
        self.handle.exit(0);
    }
}

fn closed(handle: &AppHandle, label: &str) {
    let desktop = handle.state::<Arc<Desktop>>();
    let Some(app) = handle.try_state::<Arc<App>>().map(|a| a.inner().clone()) else {
        return;
    };
    if label == SETUP {
        desktop.setup_exists.store(false, Ordering::SeqCst);
        app.publish();
        if desktop.quitting.load(Ordering::SeqCst) {
            return;
        }
        if !app.onboarding_complete() {
            desktop.quit();
        } else {
            app.show_pet();
        }
    } else {
        app.publish();
    }
}

fn menu_event(handle: &AppHandle, id: &str) {
    let desktop = handle.state::<Arc<Desktop>>().inner().clone();
    let Some(app) = handle.try_state::<Arc<App>>().map(|a| a.inner().clone()) else {
        return;
    };
    match id {
        "toggle" => {
            if desktop.visible(pet::LABEL) {
                desktop.hide_pet();
            } else {
                app.show_pet();
            }
            desktop.refresh_tray();
        }
        "setup" => app.open_setup(),
        "settings" => app.open_settings(),
        "pause" => {
            let paused = !app.settings().paused;
            app.set_paused(paused);
            desktop.refresh_tray();
        }
        "quit" => desktop.quit(),
        #[cfg(windows)]
        "check-updates" => crate::updates::check_from_tray(handle),
        other => {
            if let Some((_, _, url)) = LINKS.iter().find(|(k, _, _)| *k == other) {
                if desktop.open_url(url).is_err() {
                    use tauri_plugin_dialog::DialogExt;
                    handle
                        .dialog()
                        .message(format!("Open {url} in your browser."))
                        .title("Could not open MISO's website")
                        .show(|_| {});
                }
            }
        }
    }
}

impl Effects for Desktop {
    fn publish(&self, snapshot: &Value) {
        for label in WINDOWS {
            self.send(label, "snapshot-changed", snapshot.clone());
        }
    }

    fn reply(&self, value: &Value) {
        if !self.panels_visible() {
            pet::show(&self.handle);
        }
        self.send(pet::LABEL, "reply", value.clone());
    }

    fn open_setup(&self) {
        self.close_popup();
        pet::hide(&self.handle);
        if let Some(w) = self.window(SETTINGS) {
            let _ = w.hide();
        }
        if self.setup_exists.swap(true, Ordering::SeqCst) {
            self.show_window(SETUP);
            return;
        }
        let (w, h, mw, mh) = match self.handle.primary_monitor() {
            Ok(Some(m)) => {
                let s = m.scale_factor();
                let a = m.work_area();
                let (aw, ah) = (
                    f64::from(a.size.width) / s - 40.0,
                    f64::from(a.size.height) / s - 40.0,
                );
                (aw.min(980.0), ah.min(810.0), aw.min(720.0), ah.min(600.0))
            }
            _ => (980.0, 810.0, 720.0, 600.0),
        };
        self.panel(SETUP, "Set up MISO", (w, h), (mw, mh), !self.smoke);
    }

    fn open_settings(&self, onboarding_complete: bool) {
        self.close_popup();
        if self.visible(SETUP) {
            if !onboarding_complete {
                self.show_window(SETUP);
                return;
            }
            if let Some(w) = self.window(SETUP) {
                let _ = w.close();
            }
        }
        if self.window(SETTINGS).is_some() {
            self.show_window(SETTINGS);
            return;
        }
        self.panel(
            SETTINGS,
            "MISO - Your Little Butler · Settings",
            (860.0, 800.0),
            (660.0, 600.0),
            !self.smoke,
        );
    }

    fn show_pet(&self) {
        if !self.pet_ready.load(Ordering::SeqCst) {
            return;
        }
        if self.workflow_home.lock().unwrap().is_none() {
            let a = self.anchor();
            self.place(a.x, a.y);
        }
        if let Some(w) = self.window(pet::LABEL) {
            let _ = w.set_always_on_top(true);
        }
        pet::show(&self.handle);
    }

    fn hide_pet(&self) {
        pet::hide(&self.handle);
    }

    fn pet_visible(&self) -> bool {
        self.visible(pet::LABEL)
    }

    fn panels_visible(&self) -> bool {
        self.visible(SETUP) || self.visible(SETTINGS)
    }

    fn setup_open(&self) -> bool {
        self.setup_exists.load(Ordering::SeqCst)
    }

    fn focus_setup(&self) {
        self.show_window(SETUP);
    }

    fn finish_setup_windows(&self) {
        if let Some(w) = self.window(SETTINGS) {
            let _ = w.hide();
        }
        if let Some(w) = self.window(SETUP) {
            let _ = w.close();
        }
    }

    fn notify(&self, title: &str, body: &str, silent: bool) {
        let mut n = self.handle.notification().builder().title(title).body(body);
        if silent {
            n = n.silent();
        }
        let _ = n.show();
    }

    fn open_url(&self, url: &str) -> Result<()> {
        self.handle
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| Failure::msg("MISO could not open your browser."))
    }

    fn set_hotkey(&self, value: &str) -> Result<()> {
        let mut current = self.hotkey.lock().unwrap();
        if *current == value {
            return Ok(());
        }
        let unavailable = || {
            Failure::msg(
                "This hotkey is unavailable or already in use. Choose another combination. Your previous hotkey was kept.",
            )
        };
        let shortcuts = self.handle.global_shortcut();
        if !value.is_empty() && !self.smoke {
            let shortcut: Shortcut = shortcut_text(value).parse().map_err(|_| unavailable())?;
            let handle = self.handle.clone();
            shortcuts
                .on_shortcut(shortcut, move |_, _, event| {
                    if event.state == ShortcutState::Pressed {
                        handle.state::<Arc<Desktop>>().quick_add();
                    }
                })
                .map_err(|_| unavailable())?;
        }
        if !current.is_empty() && !self.smoke {
            if let Ok(old) = shortcut_text(&current).parse::<Shortcut>() {
                let _ = shortcuts.unregister(old);
            }
        }
        *current = value.to_string();
        Ok(())
    }

    fn set_autostart(&self, enabled: bool) -> Result<()> {
        let launcher = self.handle.autolaunch();
        let r = if enabled {
            launcher.enable()
        } else {
            launcher.disable()
        };
        r.map_err(|_| Failure::msg("MISO could not change the start-at-login setting."))
    }

    fn begin_quick(&self) -> bool {
        let mut home = self.workflow_home.lock().unwrap();
        if home.is_some() {
            return true;
        }
        let anchor = self.anchor();
        *home = Some(anchor);
        drop(home);
        let (area, scale) = self.work_area(anchor);
        let placement = workflow_placement(area);
        if let Some(app) = self.app() {
            *app.pet_layout.lock().unwrap() = Some(placement.layout.clone());
        }
        if let Some(w) = self.window(pet::LABEL) {
            let _ = w.set_size(LogicalSize::new(pet::WIDTH, placement.height));
            let position = LogicalPosition::new(placement.window.x, placement.window.y);
            let _ = w.set_position(position.to_physical::<i32>(scale));
            let _ = w.set_focus();
            let _ = w.set_ignore_cursor_events(false);
        }
        self.send(pet::LABEL, "pet-layout", placement.layout);
        true
    }

    fn end_quick(&self) {
        let home = self.workflow_home.lock().unwrap().take();
        if let Some(home) = home {
            if let Some(w) = self.window(pet::LABEL) {
                let _ = w.set_size(LogicalSize::new(pet::WIDTH, pet::HEIGHT));
            }
            self.place(home.x, home.y);
        }
    }

    fn place_pet(&self, x: f64, y: f64) {
        if self.workflow_home.lock().unwrap().is_some() {
            return;
        }
        self.place(x, y);
        self.save_position_later();
    }

    fn refresh_tray(&self) {
        let tray = self.tray.lock().unwrap();
        if let (Some(tray), Ok(menu)) = (tray.as_ref(), self.menu()) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_origin_is_trusted() {
        for ok in [
            "http://tauri.localhost/renderer/index.html?view=setup",
            "tauri://localhost/renderer/index.html",
        ] {
            assert!(app_origin(&url::Url::parse(ok).unwrap()), "{ok}");
        }
        for bad in [
            "https://evil.example/",
            "http://tauri.localhost.evil.example/",
            "file:///C:/x.html",
            "http://localhost:1420/",
        ] {
            assert!(!app_origin(&url::Url::parse(bad).unwrap()), "{bad}");
        }
    }
}
