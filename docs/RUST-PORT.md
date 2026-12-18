# Rust (Tauri 2) port: plan and checklist

The Rust/Tauri implementation is maintained alongside the Electron build. Phase 7 tracks the remaining checks for a signed release and automatic migration.

## MISO 1.0.13 stable

On December 18, 2026, [MISO 1.0.13](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/tag/v1.0.13-preview.1) became the stable Windows x64 release. GitHub retains the original tag for link compatibility. The published installer uses Rust 1.94.0 and Tauri 2.13.1. It is unsigned and distributed with a SHA-256 checksum for manual installation. The [verification record](VERIFICATION.md#miso-1013-rusttauri-verification) lists the scope of the release checks.

Promotion to stable kept the same installer bytes. Signed updates, the installer ID transition, and live service acceptance remain tracked below. The previous [Electron 1.0.12 release](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/tag/v1.0.12) remains available.

## Goal

Replace the Electron main process (`src/main/`) with a Rust backend on Tauri 2 while keeping the
existing TypeScript renderer (`src/renderer/`) and shared contract (`src/shared/types.ts`). The
renderer keeps calling `window.butler`; a Tauri initialization script provides that object, so
`ButlerAPI` stays the single contract between UI and backend.

The Electron app stays buildable until the remaining parity and migration checks pass. The Rust app is the default source launcher and the current Windows download.

## Non-negotiable constraints (from AGENTS.md)

- Existing users keep their profile: accounts, Google refresh tokens, AI settings, cache. The
  vault in `%APPDATA%\butler-desktop` (or `miso-recovery`) is encrypted with Electron
  `safeStorage`; the Rust app must decrypt and migrate it, never silently replace it.
- Same installer GUID `d42cf777-6b55-53ad-8b39-da340cc05379`, same app ID `dev.butler.desktop`.
- Credentials stay in the backend; renderer stays isolated; edit/delete keep explicit confirmation.
- Manual calendar features work with AI disabled.
- Automated checks use synthetic accounts/profiles and mocked providers only.

## Layout

```
src-tauri/            Rust crate (Tauri 2)
  src/main.rs         entry
  src/lib.rs          app setup, windows, commands
  src/bridge.js       window.butler shim (mirrors src/main/preload.ts)
  src/pet.rs          pet window, click-through cursor sampling
  src/vault.rs        Electron safeStorage vault reader (migration)
  tauri.conf.json     frontendDist = ../dist (serves renderer + assets)
src/renderer, src/shared   unchanged TypeScript, built by scripts/build.mjs
```

Build output goes outside OneDrive: set `CARGO_TARGET_DIR` (e.g. `%LOCALAPPDATA%\miso-target`)
when building. `src-tauri/target` and `src-tauri/gen` are git-ignored.

## Electron → Rust mapping

| Electron / Node | Rust / Tauri |
| --- | --- |
| `BrowserWindow` (pet, setup, settings) | `WebviewWindowBuilder`, `?view=` query preserved |
| `preload.ts` / `contextBridge` | `initialization_script` (`bridge.js`) over `window.__TAURI__` (`withGlobalTauri`; see Phase 2 security item) |
| `ipcMain.handle` + sender check | `#[tauri::command]` + window-label check + capability file |
| `setIgnoreMouseEvents(…, {forward})` + cursor poll | `set_ignore_cursor_events` + cursor poll thread (no forward mode) |
| `Tray`, `globalShortcut`, `Notification`, `dialog`, `shell`, login item | Tauri tray API; `tauri-plugin-global-shortcut`, `-notification`, `-dialog`, `-opener`, `-autostart` |
| `powerMonitor` `resume` | wall-clock jump detection in the scheduler tick |
| `safeStorage` + `electron-store` | DPAPI-protected key + AES-256-GCM (read legacy), new vault via DPAPI/keyring |
| `google-auth-library`, `@googleapis/calendar` | `reqwest` + hand-written OAuth PKCE loopback + Calendar REST |
| `luxon`, `rrule`, `zod` | `chrono` / `chrono-tz`, `rrule` crate, `serde` validation |
| `electron-updater` | `tauri-plugin-updater` (after a bridge release) |
| Vitest suites, `smoke.ts` | `cargo test` with mocked provider; renderer Vitest stays |

## Checklist

Legend: `[x]` done and verified by the noted command · `[~]` done, needs manual desktop check ·
`[ ]` not started · `[!]` blocked.

### Phase 0: scaffold
- [x] Branch `feat/tauri-port` (`git checkout -b`)
- [x] `src-tauri/` crate compiles (`cargo build`, Tauri 2.11.6 on rustc 1.87; `cargo clippy --all-targets` clean)
- [x] Renderer served from `dist/` and loads `renderer/index.html` in a Tauri window (debug log: `loaded http://tauri.localhost/renderer/index.html`)
- [x] `window.butler` shim mirrors every `ButlerAPI` method and event (`src-tauri/src/bridge.js`; `snapshot` answered by Rust, unported channels return an error). Rust → renderer events verified with a temporary probe: `pet-visible` and `snapshot-changed` delivered after page load (`on_page_load` replaces Electron `did-finish-load`)
- [x] CSP (`connect-src 'none'`) does not break Tauri IPC (debug log shows `[ipc:pet] snapshot` reaching Rust; which IPC transport Tauri picked under this CSP is not yet checked)
- [x] `.gitignore` covers `src-tauri/target`, `src-tauri/gen` (builds use `CARGO_TARGET_DIR=%LOCALAPPDATA%/miso-target`)
- [x] Electron checks still green (`npm run format:check`; `npm run check` exit 0, 199 tests)

### Phase 1: spikes (go/no-go gate)
- [x] Transparent, frameless, always-on-top, skip-taskbar pet window (Win32 styles: TOPMOST + LAYERED; DPI-aware capture shows the cat over the desktop with no background)
- [x] Click-through outside renderer hit regions via cursor polling (DPI-correct): DPI-aware harness moved the cursor onto the cat at 125% scaling → `WS_EX_TRANSPARENT` off; restored → on. Region parsing/hit tests in `cargo test`. Clicking through to the desktop and dragging (`move` not ported yet) remain manual
- [~] Pet stays above fullscreen apps (manual, not yet checked)
- [x] Synthetic Electron vault written by `scripts/make-synthetic-vault.mjs` (Electron 44 `safeStorage`, synthetic account only)
- [x] Rust decrypts synthetic vault: `Local State` key (DPAPI) + `v10` AES-GCM payload (`node scripts/make-synthetic-vault.mjs <dir>`, then `MISO_SYNTHETIC_PROFILE=<dir> cargo test -- --ignored`); real profiles `butler-desktop` and `miso-recovery` checked for prefixes only: `DPAPI` key, `v10` vault
- [x] Rust decrypts nested per-secret values (double encryption)
- [x] **Gate: both spikes pass** (remaining manual checks above do not block Phase 2)
- [x] `ipc_invoke` is async so network work stays off the UI thread

### Phase 2: core backend
- [x] Profile selection identical to Electron (`src-tauri/src/profile.rs`, unit-tested): `--user-data-dir`, then `miso-recovery-selected` marker / `--recovery-profile`, then `butler-desktop`; dev builds refuse real profiles unless explicitly allowed; never write to the Electron profile (rollback stays possible). Rust data: `--data-dir`, else `<user-data-dir>.rust` for isolated runs (so a test never creates the real data dir and blocks the real migration), else `%APPDATA%/dev.butler.desktop` (`/dev` in debug builds). **Never run a release build without flags before Phase 7** — it would migrate the real profile; real profiles in debug only with `MISO_ALLOW_REAL_PROFILE=1`
- [x] Web-only staging directory: `build.rs` copies the renderer and public assets into `src-tauri/web/` (gitignored) and `frontendDist` points there; `oauth-client.json`, source maps and the Electron bundle are never served (checked: 0 such files staged). The OAuth client is embedded at build time from the same env vars as `scripts/build.mjs` (`BUTLER_PUBLIC_*` in release, `BUTLER_GOOGLE_*` in debug) and loaded by `oauth_config.rs` (3 ported tests)
- [~] Security: capabilities grant the pages only `core:event:default` (unit test); plugins are called from Rust only. `withGlobalTauri` is still on (the bridge needs `core.invoke` and the event API); the isolation pattern is not evaluated yet
- [x] Settings model + defaults (serde, mirrors `Settings`; `src-tauri/src/settings.rs`)
- [x] New encrypted vault + one-time migration from Electron vault (never overwrite on failure): `src-tauri/src/store.rs`, DPAPI-sealed `vault.bin` with app entropy, atomic write-then-rename, all-or-nothing secret migration, Electron onboarding/repair rules, cache field allow-list. Saved settings parse leniently like Electron (bad/null field → default, recorded), accounts stay strict. Tests: fresh/reopen, corrupt vault untouched, reset, onboarding rules, cache; ignored tests migrate a synthetic profile where **every** `Settings` field is non-default (2 accounts, 5 secret kinds incl. AI key and `anthropicKey`, cache, fired) and compare field-by-field against the generator's `expected.json`; `butler.json` is byte-identical afterwards. End-to-end: app started with `--user-data-dir=<synthetic> --data-dir=<scratch>` migrated once, then reopened the Rust vault; vault file contains no plaintext
- [ ] Read-only dry run of the migration parser on the owner's real profile (prints pass/fail, counts, dropped field names only; no `vault.bin` written). **Needs owner approval**
- [~] Startup error dialog for store failures (`startup_failure` in `lib.rs`: writes `startup-status.json`, shows the support code, exits; never resets data). Not exercised yet; the Electron `VAULT_UNREADABLE` → recovery-profile prompt is not ported
- [x] Unscoped legacy `googleRefreshToken` → `googleRefreshToken:legacy` account migration (`App::startup`; test `legacy_unscoped_token_becomes_a_legacy_account`)
- [ ] Non-Windows secure storage (keyring) — Windows-only today, matching current release targets
- [x] Snapshot + `snapshot-changed` publishing: every field of the TS `Snapshot` and `Settings` interfaces (test parses `src/shared/types.ts` and compares key sets); default OAuth client id masked; `hasApiKey` via `aiKey()` incl. `anthropicKey`
- [x] Command dispatcher (`app.rs`, testable through an `Effects` trait): trusted window label **and** app-origin URL check, onboarding gate that also opens setup, AI credential errors on `command`/`choose` clear the fingerprint and open settings, exact Electron error strings. Test `every_bridge_channel_is_routed` reads `bridge.js`: all 29 invoke channels are routed and the 4 send channels are known
- [~] `secureWindow()` guards: navigation limited to the app origin (`on_navigation`), new windows denied (`on_new_window`), caller origin checked in `ipc_invoke`/`ipc_send`, devtools off in release. **Not done:** denying WebView2 permission requests (WebView2 prompts the user rather than granting; denying outright needs `with_webview` + webview2-com)
- [x] Setup and settings windows (`desktop.rs`, same sizes/titles as Electron, built off the event-loop thread), pet reveal and placement via the ported `petPlacement`/`workflowPlacement` (5 layout tests), quick-add workflow resize. Verified live by the self-test. Display recovery: the pet is re-placed on scale-factor change and whenever its anchor falls outside every work area (5 s check), replacing Electron's `display-removed`/`display-metrics-changed` handlers; not exercised with a real monitor unplug (manual)
- [~] Pet load watchdog (`lib.rs`): if the pet page has not loaded after 20 s it is reloaded once; after another 20 s MISO shows the `WINDOW_LOAD_FAILED` startup dialog and exits 1 (Electron `did-fail-load`). Not yet exercised with a real hang; WebView2 error capture via `log` not done. Original issue: after a crash/forced kill, WebView2 helpers linger 5–15 s and a relaunch then never loads the page (no pet, no error). Hook the `log` crate in debug to capture the real error; recover or report (also affects restart after update)
- [~] Tray menu (same items, pause checkbox, links with error dialog), global hotkey (register-before-unregister, Electron error text; a test proves every form `hotkeyPattern` allows parses as a shortcut), notifications (silent when sound is off), start at login (`tauri-plugin-autostart`), single instance (reveals the pet). Tray, hotkey press, toast and autostart still need manual verification. Installed Windows builds reuse Electron's Run entry name during profile migration.
- [x] Input validation equivalent to `patchSchema` (strict, hotkey message, quiet-hours regex, integer ranges), `secretSchema` (strict), `aiSetupSchema` (`models::setup_config`); ticket UUIDs, id/key length limits, delete scope enum, `help` topic allowlist, `open-calendar-event` HTTPS Google Calendar link rule (tested)
- [~] Background behaviour: reminder timer task (sleeps the engine's delay, at most 60 s, woken on changes) and `pollMinutes` refresh are wired. **Deviation:** no power-resume hook (Electron `powerMonitor.resume` forced a sync); the 60 s cap re-checks reminders after sleep, and calendars refresh on the next poll

### Phase 3: Google
- [~] OAuth PKCE loopback sign-in, token refresh, revocation (`calendar/google.rs`; loopback state/404/cancel tested against a real local socket; rotated refresh tokens are saved only while the account exists). ID token: issuer/audience/expiry/verified email checked; the signature check is replaced by TLS-direct receipt per OIDC Core 3.1.3.7 — **a deliberate deviation** from Electron's `verifyIdToken`. Wired to `connect`/`remove-account`; **live Google sign-in not yet run** (manual)
- [~] Calendar provider (list calendars/events, create/update/delete, If-Match, retryRead) — ported tests pass and the flows run end-to-end against the mock; **not yet run against live Google** (manual)
- [x] Account routing (`acct:<id>:<cal>` scoping, JS-identical `encodeURIComponent`) (`calendar/accounts.rs`), incl. legacy-account remap on sign-in
- [x] Sync service (sync tokens, 410 reset, 35-day window, per-account serialization; `sync()` queued like `syncQueue`; status text as Electron)
- [x] Reminder engine (plans, quiet hours, snooze/done, missed) as a pure state machine (`reminders.rs`; keys byte-identical to `JSON.stringify` so migrated fired history still matches); delivery tested once-only with notification and alert reply

### Phase 4: manual calendar
- [x] Manual create (works with AI off: test + self-test)
- [x] Edit preview → ticket → confirm/cancel
- [x] Delete preview (instance/series) → ticket → confirm/cancel (nothing deleted before confirmation; invalid tickets and scopes rejected)

### Phase 5: AI (optional path)
- [~] Provider requests (Anthropic, OpenAI, Gemini, compatible, Ollama) with retries/deadlines (`nlu/transport.rs`, `nlu/input.rs`; paused-clock tests for backoff and the 90 s Gemini deadline). **No live provider called yet** (manual)
- [x] Model discovery + ranking, verified draft configuration (`configure-ai` saves only after verification; key never in the snapshot — tested). Fingerprint byte-identical to Electron (vectors generated by the TS function: `scripts/ai-fingerprint-vectors.mjs` → `src-tauri/tests/fingerprint-vectors.json`); `anthropicKey` fallback kept
- [x] Intent schema + `parseIntent` (`nlu/schema.rs`; Gemini JSON schema exported from the zod schema); command controller (clarify/select/scope/confirm) (`controller.rs`)
- [x] Sanitized error classification (`error.rs`, `nlu/transport.rs`; tests assert remote text never appears)

### Phase 6: verification
- [x] Self-test exits gracefully with a real status: `miso.exe --user-data-dir=<empty> --data-dir=<scratch> --mock-calendar --self-test` (debug builds only; the mock and the flag are compiled out of release) → `[selftest] PASS`, exit 0. A plain close (`taskkill` without `/F`) during setup also exits 0
- [x] Port unit tests to `cargo test`: 138 pass with `--include-ignored` (136 + 2 synthetic-profile migration tests), clippy `--all-targets` clean
- [~] Smoke equivalent: `selftest.rs` drives the real bridge, IPC trust checks and windows through gated rejection → connect → forced sync → finish setup → manual create → AI-off rejection → delete preview/cancel → strict save → quick add → settings, then asserts pet visible / setup closed / settings open. It does not yet cover everything in the 1512-line `src/main/smoke.ts` (AI setup UI, edit dialogs, account removal UI, reset UI)

### Phase 7: shipping and migration
- [~] NSIS bridge hook looks up Electron's stable GUID using its 64-bit registry view, runs the old uninstaller with `/KEEP_APP_DATA`, and aborts on removal errors. An all-users upgrade requires all-users setup. Elevated setup stops if it finds a legacy per-user installation. Remove that installation from Windows Settings while keeping saved data, then run Tauri setup. The current Tauri bundle registers under `MISO`; preserving the original registration GUID across the engine switch is still open. The local elevated all-users handoff from Electron 1.0.11 to Rust 1.0.13 preserved the original encrypted profile files. A signed updater handoff remains to be tested.
- [~] The owner selected Tauri's built-in updater. The Rust app reads `latest.json` and requires an installer signature bound to the announced version. The tray check and background polling are restricted to installed Windows release builds configured with the owner's public updater key. The app asks before download and again before installation. The future signed bridge workflow can also publish `latest.yml` and a blockmap for Electron clients. The public 1.0.13 release supports manual installation.
- [~] `release-tauri.yml` stages Authenticode signing via SignPath, packages the signed executable, signs the final installer with the Tauri key, and generates both manifests. The Electron release workflow remains available during the port. A real SignPath workflow run and a live two-version update check are pending.
- [x] `npm run test:installer` exercises the actual Tauri hook with isolated HKCU registrations and files. Eight Tauri cases cover fresh install, same and changed install directories, missing install location, nonzero removal, reboot required, a missing uninstaller, and elevated setup declining a per-user handoff. They run alongside eleven Electron fixtures.
- [~] Startup applies the saved start-at-login choice using the same Windows Run value as Electron for registered installs. Verify the migrated entry in a disposable Windows environment.

### Phase 8: cleanup
- [ ] Remove Electron main/preload and dependencies
- [ ] Update AGENTS.md, README, CONTRIBUTING, docs; refresh Graphify map

## Building and signing the Windows bridge

Use Node 22.12 or newer and a Rust 1.94 or newer toolchain. From the repository root on Windows, run `npm run build`, then `cargo build --manifest-path src-tauri/Cargo.toml --release --locked` to compile the app and stage the web assets. Run `npx --yes @tauri-apps/cli@2.13.1 bundle --bundles nsis` to package it. Follow the public OAuth configuration for a distributable build. Run `npm run test:installer` for the isolated hook fixtures.

The owner generates the updater key pair with `npx --yes @tauri-apps/cli@2.13.1 signer generate --write-keys <path-outside-repo>` and retains the private backup. Set the repository variable `MISO_UPDATER_PUBLIC_KEY` to the contents of the generated public key. Set `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` as GitHub Actions secrets for the Tauri workflow. The private key belongs in the signing environment. The build embeds only the public key.

To build a manual-install preview, dispatch **Tauri release** with the preview option enabled. The workflow checks startup with an isolated profile and uploads the installer and checksum. The preview uses the publisher's Google Desktop OAuth configuration.

Once the remaining Phase 7 checks pass, dispatch **Tauri release** with the preview option turned off. The workflow uses the existing SignPath project, its `app` and `installer` artifact configurations, and the public Google OAuth release inputs. After the two SignPath approvals, review the draft and verify both update paths in disposable Windows installations. Use a version newer than all installed release candidates being tested. Publish the reviewed draft once the acceptance checks pass.

## Log

- 2026-12-16: Fixed and exercised the Tauri handoff hook. Tauri updater selected, with version-bound signatures and separate native confirmations. The release toolchain now requires Rust 1.94 or newer and uses Tauri CLI 2.13.1 in CI. The local synthetic vault generator now clears an inherited `ELECTRON_RUN_AS_NODE` so it can launch the Electron safeStorage fixture from the Codex desktop session.
- 2026-12-16: Verified 138 Rust tests with the synthetic Electron profile, the debug desktop self-test, 199 Electron tests, both Electron smoke checks, and all 18 NSIS fixture scenarios. Rebuilt the unsigned 7.75 MiB Tauri installer and verified its release executable starts with a fresh encrypted profile and shows setup. Generated both manifests from a temporary signed fixture and verified that generation rejects a mismatched key. The release installer itself was not run. The Graphify outputs now cover the Rust port and the bridge.

- 2026-12-15: Owner approved: local installer, release work, Electron removal (removal only after hand-checked Google sign-in + AI). Real-profile dry run **declined**. Built `MISO_1.0.13_x64-setup.exe` (7.48 MiB, `npx @tauri-apps/cli@2 build --bundles nsis`, version from `package.json`, `mainBinaryName` MISO, install mode `both`); **not run**. `src-tauri/windows/hooks.nsh`: PREINSTALL finds the Electron registration (bare GUID key, HKLM then HKCU) and runs its uninstaller as electron-builder does (`/S /KEEP_APP_DATA <mode> --updated _?=<dir>`), aborting with error level 2 on launch failure or non-zero code; an HKLM install needs admin (deviation). POSTINSTALL relaunches on `--force-run` (electron-updater runs `--updated /S --force-run`). Compiles; **hook fixture tests not written yet**. Next: port the `test-installer-upgrade.mjs` scenarios against an isolated registry key; decide the updater (Rust port reading `latest.yml` + Authenticode "SignPath Foundation" check vs `tauri-plugin-updater` with a new owner-held key); first-launch removal of Electron's Run entry; release.yml (sign exe → bundle → sign installer → manifest). The bridge installer must be SignPath-signed with the same publisher or electron-updater rejects it. Every user's real profile is migrated by the bridge release; migration is validated on synthetic profiles only.

- 2026-12-15: Added the pet load watchdog, display recovery, exit status for startup failures; release configuration compiles and is clippy-clean. Self-test PASS and 136/136 (+2 synthetic) tests after the changes. Installer not built (see Phase 7).

- 2026-12-15: Wired the app: `app.rs` (state + all 29 channels behind an `Effects` trait, 14 dispatcher tests incl. channel coverage and snapshot shape), `desktop.rs` (windows, tray, hotkey, notifications, autostart, placement), `layout.rs`, `oauth_config.rs`, web staging in `build.rs`, debug `--self-test`. Results: 138/138 Rust tests, clippy clean, self-test PASS on an empty synthetic profile with the mock calendar; Electron `npm run format:check` and `npm run check` (199 tests) still green.

- 2026-12-15: Ported calendar (Google REST + PKCE sign-in, account routing, manual service, mapping), sync, reminder engine, AI transport/parser/discovery/configure and the command controller as Rust modules with their TS test suites ported case by case: 109 `cargo test --lib` tests pass, 0 warnings. Not yet wired into IPC/windows.

- 2026-12-15: plan written; branch created.
- 2026-12-15: Phase 0 scaffold and Phase 1 spikes done. Notes: display scale is 1.25 on the dev
  machine, so all window maths converts physical ↔ logical; DPI-unaware tools report virtualized
  coordinates. Debug builds forward renderer `error`/`unhandledrejection` and IPC channel names to stderr.
- 2026-12-15: review fixes: async dispatcher, page-load publishing, verified hover toggle and event
  delivery, reproducible vault generator (`scripts/make-synthetic-vault.mjs`, test is `#[ignore]`).
- 2026-12-15: Phase 2 started: profile selection, DPAPI store with read-only Electron migration,
  store-backed snapshot and onboarding gate. 17 Rust tests + 2 synthetic-profile tests pass; clippy
  clean; `npm run format:check` and `npm run check` exit 0.
- 2026-12-15: review fixes: isolated data dir for `--user-data-dir` runs (confirmed no Rust vault was
  ever written to the real `%APPDATA%/dev.butler.desktop`), lenient settings migration, full-field
  synthetic profile. 21 Rust tests pass with `--include-ignored`.
