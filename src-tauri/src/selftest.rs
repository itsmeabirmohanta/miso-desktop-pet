//! Debug-only end-to-end check (`--self-test --mock-calendar` with isolated
//! `--user-data-dir`/`--data-dir`). Drives onboarding and manual calendar
//! flows through the real bridge, IPC trust checks, dispatcher and windows,
//! against the synthetic calendar. Never touches the network or a real account.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

use crate::app::Effects;
use crate::desktop::{Desktop, SETTINGS, SETUP};
use crate::pet;

const SCRIPT: &str = r#"
(async () => {
  const b = window.butler;
  const say = (m) => window.__TAURI__.core.invoke('ipc_send', { channel: 'renderer-error', args: ['SELFTEST ' + m] });
  const must = (ok, m) => { if (!ok) throw new Error(m); };
  const rejects = async (p, text) => {
    try { await p; } catch (e) { must(!text || e.message.includes(text), 'wrong error: ' + e.message); return; }
    throw new Error('expected a rejection: ' + text);
  };
  try {
    let s = await b.snapshot();
    must(!s.setupReady && !s.connected, 'fresh profile is not ready');
    await rejects(b.createManual({}), 'complete onboarding');
    s = await b.connect();
    must(s.accounts.length === 1 && s.accounts[0].connected, 'one connected account');
    say('step connected ' + s.status);
    await rejects(b.finishSetup(), 'Sync your Google calendars');
    s = await b.sync();
    must(s.setupReady && s.calendars.length >= 1 && s.settings.petCalendars.task, 'pet calendars created');
    await b.finishSetup();
    await new Promise((r) => setTimeout(r, 800));
    s = await b.snapshot();
    must(s.settings.onboardingCompleted, 'onboarded');
    say('step onboarded');
    const created = await b.createManual({ accountId: s.accounts[0].id, category: 'task', title: 'Synthetic self-test task',
      start: '2099-01-01', allDay: true, yearly: false, reminders: [0] });
    must(created.success, 'manual create');
    await rejects(b.command('dentist tomorrow'), 'AI is optional');
    const preview = await b.previewDelete(s.calendars[0].id, 'event', 'instance');
    await b.cancelDelete(preview.ticket);
    await rejects(b.save({ evil: 1 }));
    s = await b.save({ sound: false, pollMinutes: 3 });
    must(s.settings.sound === false && s.settings.pollMinutes === 3, 'settings saved');
    must(await b.beginQuick(), 'quick add opens');
    await b.endQuick();
    await b.settings();
    say('done');
  } catch (e) {
    say('fail ' + (e && e.message ? e.message : e));
  }
})();
"#;

pub fn start(handle: AppHandle) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let desktop = handle.state::<Arc<Desktop>>().inner().clone();
        while !desktop.pet_ready.load(Ordering::SeqCst) {
            if started.elapsed() > Duration::from_secs(30) {
                finish(&handle, false, "pet page never loaded");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match handle
            .get_webview_window(pet::LABEL)
            .map(|w| w.eval(SCRIPT))
        {
            Some(Ok(())) => {}
            _ => finish(&handle, false, "could not run the script"),
        }
        std::thread::sleep(Duration::from_secs(90));
        finish(&handle, false, "timed out");
    });
}

/// Messages from the script (via the bridge's `renderer-error` channel).
pub fn report(handle: &AppHandle, message: &str) {
    eprintln!("[selftest] {message}");
    if let Some(reason) = message.strip_prefix("fail ") {
        finish(handle, false, reason);
    } else if message == "done" {
        let handle = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let desktop = handle.state::<Arc<Desktop>>();
            let checks = [
                ("pet visible", desktop.pet_visible()),
                ("setup closed", handle.get_webview_window(SETUP).is_none()),
                (
                    "settings open",
                    handle.get_webview_window(SETTINGS).is_some(),
                ),
            ];
            let failed: Vec<&str> = checks
                .iter()
                .filter(|(_, ok)| !ok)
                .map(|(n, _)| *n)
                .collect();
            finish(&handle, failed.is_empty(), &failed.join(", "));
        });
    }
}

fn finish(handle: &AppHandle, ok: bool, detail: &str) {
    let desktop = handle.state::<Arc<Desktop>>();
    if desktop.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    eprintln!("[selftest] {} {detail}", if ok { "PASS" } else { "FAIL" });
    // AppHandle::exit does not carry the code to the process; a CI-style
    // check needs a real exit status.
    std::process::exit(if ok { 0 } else { 1 });
}
