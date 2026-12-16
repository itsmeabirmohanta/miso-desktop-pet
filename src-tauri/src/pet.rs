//! The pet window: transparent, frameless, always on top, and click-through
//! everywhere except the hit regions the renderer reports.
//!
//! Electron used `setIgnoreMouseEvents(ignore, { forward: true })` plus a
//! cursor poll (src/main/index.ts, `sampleCursor`). Tauri has no forward
//! mode, so the poll alone decides when the window accepts the mouse.

use serde::Deserialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub const LABEL: &str = "pet";
pub const WIDTH: f64 = 380.0;
pub const HEIGHT: f64 = 440.0;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Default)]
pub struct PetState {
    pub regions: Mutex<Vec<Rect>>,
    pub dragging: AtomicBool,
}

/// Validate renderer hit regions like Electron's `regionSchema`: at most four
/// rectangles inside the 380x600 pet surface.
pub fn parse_regions(value: &serde_json::Value) -> Option<Vec<Rect>> {
    let rects: Vec<Rect> = serde_json::from_value(value.clone()).ok()?;
    let within = |v: f64, max: f64| v.is_finite() && (0.0..=max).contains(&v);
    (rects.len() <= 4
        && rects.iter().all(|r| {
            within(r.x, 380.0)
                && within(r.y, 600.0)
                && within(r.width, 380.0)
                && within(r.height, 600.0)
        }))
    .then_some(rects)
}

/// True when a cursor at logical offset (x, y) from the window origin is over
/// a hit region.
pub fn inside(regions: &[Rect], x: f64, y: f64) -> bool {
    regions
        .iter()
        .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height)
}

pub fn create(app: &AppHandle, bridge: &str) -> tauri::Result<WebviewWindow> {
    let pet = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("renderer/index.html".into()))
        .title("MISO")
        .inner_size(WIDTH, HEIGHT)
        .transparent(true)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .shadow(false)
        .focused(false)
        .visible(false)
        .devtools(cfg!(debug_assertions))
        .initialization_script(bridge)
        .on_navigation(crate::desktop::app_origin)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        // Electron `did-finish-load`: listeners exist only once the page has loaded.
        .on_page_load(|webview, payload| {
            if cfg!(debug_assertions) {
                eprintln!(
                    "[page:{}] {:?} {}",
                    webview.label(),
                    payload.event(),
                    payload.url()
                );
            }
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let handle = webview.app_handle();
                let desktop = handle.state::<std::sync::Arc<crate::desktop::Desktop>>();
                desktop.pet_ready.store(true, Ordering::SeqCst);
                if let Some(app) = handle.try_state::<std::sync::Arc<crate::app::App>>() {
                    use crate::app::Effects;
                    if app.onboarding_complete() && !desktop.setup_open() && !app.smoke {
                        app.show_pet();
                    }
                    app.publish();
                }
                emit_visible(handle, webview.is_visible().unwrap_or(false));
            }
        })
        .build()?;
    pet.set_ignore_cursor_events(true)?;
    let handle = app.clone();
    pet.on_window_event(move |event| {
        if let tauri::WindowEvent::ScaleFactorChanged { .. } = event {
            // Electron `recoverPetPlacement` on display changes.
            let desktop = handle.state::<std::sync::Arc<crate::desktop::Desktop>>();
            desktop.close_popup();
            let anchor = desktop.anchor();
            desktop.place(anchor.x, anchor.y);
            if let Some(app) = handle.try_state::<std::sync::Arc<crate::app::App>>() {
                app.publish();
            }
        }
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            if !handle
                .state::<std::sync::Arc<crate::desktop::Desktop>>()
                .quitting
                .load(Ordering::SeqCst)
            {
                api.prevent_close();
                hide(&handle);
                use crate::app::Effects;
                handle
                    .state::<std::sync::Arc<crate::desktop::Desktop>>()
                    .refresh_tray();
            }
        }
    });
    Ok(pet)
}

fn emit_visible(app: &AppHandle, visible: bool) {
    let _ = app.emit_to(EventTarget::webview_window(LABEL), "pet-visible", visible);
}

pub fn show(app: &AppHandle) {
    if let Some(pet) = app.get_webview_window(LABEL) {
        let _ = pet.unminimize();
        let _ = pet.show();
        emit_visible(app, true);
    }
}

pub fn hide(app: &AppHandle) {
    if let Some(pet) = app.get_webview_window(LABEL) {
        let _ = pet.hide();
        emit_visible(app, false);
    }
}

/// Poll the global cursor and toggle click-through. Returns the next delay.
fn sample(app: &AppHandle, ignored: &mut Option<bool>) -> Option<u64> {
    let pet = app.get_webview_window(LABEL)?;
    let state = app.state::<PetState>();
    if !pet.is_visible().ok()? || state.dragging.load(Ordering::Relaxed) {
        return Some(250);
    }
    let cursor = pet.cursor_position().ok()?;
    let origin = pet.inner_position().ok()?;
    let scale = pet.scale_factor().ok()?;
    let x = (cursor.x - f64::from(origin.x)) / scale;
    let y = (cursor.y - f64::from(origin.y)) / scale;
    let hit = inside(&state.regions.lock().ok()?, x, y);
    let ignore = !hit;
    if *ignored != Some(ignore) && pet.set_ignore_cursor_events(ignore).is_ok() {
        *ignored = Some(ignore);
    }
    let height = f64::from(pet.inner_size().ok()?.height) / scale;
    let nearby = (-100.0..=WIDTH + 100.0).contains(&x) && (-100.0..=height + 100.0).contains(&y);
    Some(if nearby { 80 } else { 200 })
}

pub fn start_cursor_sampler(app: AppHandle) {
    std::thread::Builder::new()
        .name("pet-cursor".into())
        .spawn(move || {
            let mut ignored = Some(true);
            loop {
                let delay = sample(&app, &mut ignored).unwrap_or(250);
                std::thread::sleep(Duration::from_millis(delay));
            }
        })
        .expect("spawn cursor sampler");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn regions_follow_electron_limits() {
        assert!(parse_regions(&json!([{ "x": 0, "y": 0, "width": 380, "height": 600 }])).is_some());
        assert!(parse_regions(&json!([{ "x": 0, "y": 0, "width": 381, "height": 10 }])).is_none());
        assert!(parse_regions(&json!([{ "x": -1, "y": 0, "width": 1, "height": 1 }])).is_none());
        let five =
            serde_json::Value::Array(vec![json!({ "x": 0, "y": 0, "width": 1, "height": 1 }); 5]);
        assert!(parse_regions(&five).is_none());
        assert!(parse_regions(&json!("nope")).is_none());
    }

    #[test]
    fn hit_testing_is_inclusive() {
        let r = [Rect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        }];
        assert!(inside(&r, 10.0, 30.0));
        assert!(!inside(&r, 9.9, 15.0));
        assert!(!inside(&[], 0.0, 0.0));
    }
}
