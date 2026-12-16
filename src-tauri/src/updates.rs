//! Native update checks for installed Windows builds.

use std::path::Path;
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::{Mutex, oneshot};
use winreg::{RegKey, enums::*};

const INSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MISO";
const ENDPOINT: &str =
    "https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest/download/latest.json";
const PUBLIC_KEY: Option<&str> = option_env!("MISO_UPDATER_PUBLIC_KEY");

pub fn installed() -> bool {
    let args: Vec<_> = std::env::args().collect();
    if cfg!(debug_assertions)
        || ["--user-data-dir", "--data-dir", "--smoke-test"]
            .iter()
            .any(|flag| {
                args.iter()
                    .any(|arg| arg == flag || arg.starts_with(&format!("{flag}=")))
            })
    {
        return false;
    }
    let Ok(exe) = std::env::current_exe().and_then(|path| path.canonicalize()) else {
        return false;
    };
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .iter()
        .flat_map(|&hive| [KEY_WOW64_64KEY, KEY_WOW64_32KEY].map(move |view| (hive, view)))
        .any(|(hive, view)| {
            RegKey::predef(hive)
                .open_subkey_with_flags(INSTALL_KEY, KEY_QUERY_VALUE | view)
                .and_then(|key| key.get_value::<String, _>("DisplayIcon"))
                .ok()
                .and_then(|icon| Path::new(icon.trim_matches('"')).canonicalize().ok())
                .is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()))
        })
}

#[derive(Default)]
pub struct Updates(Mutex<UpdateState>);

#[derive(Default)]
struct UpdateState {
    declined: Option<String>,
    downloaded: Option<(Update, Vec<u8>)>,
}

pub fn start(handle: &AppHandle, installed: bool) {
    if !installed || PUBLIC_KEY.is_none_or(|key| key.trim().is_empty()) {
        return;
    }
    handle.manage(Updates::default());
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        loop {
            check(&handle, false).await;
            tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
        }
    });
}

pub fn check_from_tray(handle: &AppHandle) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move { check(&handle, true).await });
}

async fn check(handle: &AppHandle, manual: bool) {
    let Some(service) = handle.try_state::<Updates>() else {
        return;
    };
    let Ok(mut state) = service.0.try_lock() else {
        return;
    };
    if (manual || state.downloaded.is_none())
        && let Err(message) = check_inner(handle, &mut state, manual).await
    {
        tell(handle, message);
    }
}

async fn check_inner(
    handle: &AppHandle,
    state: &mut UpdateState,
    manual: bool,
) -> Result<(), &'static str> {
    if state.downloaded.is_none() {
        let updater = handle
            .updater_builder()
            .pubkey(PUBLIC_KEY.unwrap_or_default().trim())
            .endpoints(vec![ENDPOINT.parse().expect("valid MISO update URL")])
            .and_then(|builder| builder.timeout(Duration::from_secs(120)).build());
        let update = match updater {
            Ok(updater) => updater.check().await,
            Err(error) => Err(error),
        };
        let update = match update {
            Ok(Some(update)) => update,
            Ok(None) => {
                if manual {
                    tell(handle, "MISO is up to date.");
                }
                return Ok(());
            }
            Err(_) if !manual => return Ok(()),
            Err(_) => return Err("MISO could not check for updates. Try again later."),
        };
        if !manual && state.declined.as_deref() == Some(&update.version) {
            return Ok(());
        }
        if !ask(
            handle,
            format!("MISO {} is available. Download it now?", update.version),
            "Download",
        )
        .await
        {
            state.declined = Some(update.version);
            return Ok(());
        }
        let bytes = update
            .download(|_, _| {}, || {})
            .await
            .map_err(|_| "MISO could not download or verify the update. Try again later.")?;
        state.downloaded = Some((update, bytes));
    }
    if let Some((update, bytes)) = &state.downloaded
        && ask(
            handle,
            format!("MISO {} is ready. Restart to install it?", update.version),
            "Restart",
        )
        .await
    {
        update
            .install(bytes)
            .map_err(|_| "MISO could not start the update installer.")?;
        state.downloaded = None;
    }
    Ok(())
}

fn tell(handle: &AppHandle, message: &str) {
    handle
        .dialog()
        .message(message)
        .title("MISO Update")
        .show(|_| {});
}

async fn ask(handle: &AppHandle, message: String, confirm: &str) -> bool {
    let (send, receive) = oneshot::channel();
    handle
        .dialog()
        .message(message)
        .title("MISO Update")
        .buttons(MessageDialogButtons::OkCancelCustom(
            confirm.into(),
            "Later".into(),
        ))
        .show(move |answer| {
            let _ = send.send(answer);
        });
    receive.await.unwrap_or(false)
}
