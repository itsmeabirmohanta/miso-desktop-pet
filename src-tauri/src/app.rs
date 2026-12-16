//! The app core: state and every IPC channel from src/main/index.ts.
//! Window and OS actions go through `Effects`, so the whole dispatcher runs
//! under `cargo test` with a recording implementation and a mock calendar.

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use crate::ai_config::{self, Provider};
use crate::calendar::accounts::{AccountRouter, account_of, scoped_calendar, unpack_calendar};
use crate::calendar::google::{self, GoogleAuth, OAuthClient};
use crate::calendar::manual::ManualService;
use crate::calendar::{CATEGORIES, CalendarInfo, CalendarProvider, map_limited, text};
use crate::controller::Controller;
use crate::error::{Failure, Result};
use crate::layout::{PetLayout, valid_hotkey};
use crate::nlu::{input, models, transport::Transport};
use crate::oauth_config::OAuthDefaults;
use crate::reminders::{Reminder, ReminderEngine, Tick, event_start};
use crate::settings::{GoogleAccount, PetCalendars, Settings};
use crate::store::Store;
use crate::sync::SyncService;
use crate::time;

/// Window and operating-system actions (Electron BrowserWindow, Tray, shell…).
pub trait Effects: Send + Sync {
    fn publish(&self, snapshot: &Value);
    /// Show the pet inactive unless a panel is visible, then send `reply`.
    fn reply(&self, value: &Value);
    /// Close the popup, hide pet and settings, show or create setup.
    fn open_setup(&self);
    /// Close the popup; focus setup during onboarding, else show settings.
    fn open_settings(&self, onboarding_complete: bool);
    /// Place, show (inactive) and announce the pet window.
    fn show_pet(&self);
    fn hide_pet(&self);
    fn pet_visible(&self) -> bool;
    fn panels_visible(&self) -> bool;
    fn setup_open(&self) -> bool;
    fn focus_setup(&self);
    fn finish_setup_windows(&self);
    fn notify(&self, title: &str, body: &str, silent: bool);
    fn open_url(&self, url: &str) -> Result<()>;
    /// Register the new hotkey before releasing the old one.
    fn set_hotkey(&self, value: &str) -> Result<()>;
    fn set_autostart(&self, enabled: bool) -> Result<()>;
    fn begin_quick(&self) -> bool;
    fn end_quick(&self);
    fn place_pet(&self, x: f64, y: f64);
    fn refresh_tray(&self);
}

/// A connected account's raw provider and, for Google, its token holder.
#[derive(Clone)]
pub struct Linked {
    pub provider: Arc<dyn CalendarProvider>,
    pub auth: Option<Arc<GoogleAuth>>,
}

pub struct NewAccount {
    pub id: String,
    pub email: String,
    pub refresh_token: String,
    pub linked: Linked,
}

#[async_trait]
pub trait Google: Send + Sync {
    fn link(&self, oauth: OAuthClient, refresh_token: Option<String>) -> Linked;
    async fn sign_in(&self, oauth: OAuthClient, fx: Arc<dyn Effects>) -> Result<NewAccount>;
}

pub struct RealGoogle;

#[async_trait]
impl Google for RealGoogle {
    fn link(&self, oauth: OAuthClient, refresh_token: Option<String>) -> Linked {
        let auth = Arc::new(GoogleAuth::new(oauth, refresh_token, None));
        Linked {
            provider: Arc::new(google::GoogleProvider::new(auth.clone())),
            auth: Some(auth),
        }
    }
    async fn sign_in(&self, oauth: OAuthClient, fx: Arc<dyn Effects>) -> Result<NewAccount> {
        let signed = google::connect(oauth, |url| fx.open_url(url)).await?;
        let provider = Arc::new(google::GoogleProvider::new(signed.auth.clone()));
        Ok(NewAccount {
            id: signed.id,
            email: signed.email,
            refresh_token: signed.refresh_token,
            linked: Linked {
                provider,
                auth: Some(signed.auth),
            },
        })
    }
}

struct Flag<'a>(&'a AtomicBool);

impl Drop for Flag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn raise(flag: &AtomicBool) -> Flag<'_> {
    flag.store(true, Ordering::SeqCst);
    Flag(flag)
}

pub struct App {
    me: Weak<App>,
    pub store: Mutex<Store>,
    pub router: Arc<AccountRouter>,
    pub fx: Arc<dyn Effects>,
    links: Mutex<HashMap<String, Linked>>,
    syncs: Mutex<HashMap<String, Arc<SyncService>>>,
    calendars: Mutex<Vec<CalendarInfo>>,
    last_calendar_refresh: AtomicI64,
    status: Mutex<String>,
    setup_notice: Mutex<Option<Value>>,
    setup_notice_id: AtomicU64,
    pub pet_layout: Mutex<Option<PetLayout>>,
    engine: Mutex<ReminderEngine>,
    pub engine_wake: tokio::sync::Notify,
    pub poll_reset: tokio::sync::Notify,
    controller: Controller,
    manual: ManualService,
    connecting: AtomicBool,
    calendar_writing: AtomicBool,
    testing_ai: AtomicBool,
    background_sync: AtomicBool,
    account_generation: AtomicU64,
    onboarding_sync_generation: AtomicI64,
    sync_lock: tokio::sync::Mutex<()>,
    transport: Arc<dyn Transport>,
    oauth: OAuthDefaults,
    google: Box<dyn Google>,
    pub smoke: bool,
}

/// Channels that require completed onboarding (Electron `handle()` gate).
pub const GATED: [&str; 11] = [
    "command",
    "choose",
    "create-manual",
    "get-calendar-event",
    "open-calendar-event",
    "preview-edit",
    "confirm-edit",
    "preview-delete",
    "confirm-delete",
    "snooze",
    "done",
];

fn invalid() -> Failure {
    Failure::msg("Invalid request.")
}

fn arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&Value::Null)
}

fn utf16(s: &str) -> usize {
    s.encode_utf16().count()
}

fn string_arg(args: &[Value], i: usize, min: usize, max: usize) -> Result<String> {
    let s = arg(args, i).as_str().ok_or_else(invalid)?;
    let n = utf16(s);
    if n < min || n > max {
        return Err(invalid());
    }
    Ok(s.to_string())
}

fn uuid_arg(args: &[Value], i: usize) -> Result<String> {
    let s = arg(args, i).as_str().ok_or_else(invalid)?;
    uuid::Uuid::parse_str(s)
        .ok()
        .filter(|_| s.len() == 36)
        .ok_or_else(invalid)?;
    Ok(s.to_string())
}

fn operation(message: String, snapshot: Value) -> Value {
    json!({ "success": true, "message": message, "snapshot": snapshot })
}

static QUIET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^$|^(?:[01]\d|2[0-3]):[0-5]\d$").unwrap());

/// `patchSchema` (partial, strict). Returns the validated patch with
/// `model` trimmed.
pub fn validate_patch(value: &Value) -> Result<Map<String, Value>> {
    let Some(patch) = value.as_object() else {
        return Err(invalid());
    };
    let mut out = Map::new();
    for (key, v) in patch {
        let s = v.as_str();
        let int_in = |min: f64, max: f64| {
            v.as_f64()
                .filter(|n| n.fract() == 0.0 && *n >= min && *n <= max)
                .is_some()
        };
        let ok = match key.as_str() {
            "hotkey" => s.is_some_and(|s| utf16(s) <= 100 && (s.is_empty() || valid_hotkey(s))),
            "googleClientId" => s.is_some_and(|s| utf16(s) <= 500),
            "model" => {
                let t = s
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && utf16(t) <= 200);
                if let Some(t) = t {
                    out.insert(key.clone(), json!(t));
                    continue;
                }
                false
            }
            "selectedCalendars" => v.as_array().is_some_and(|a| {
                a.len() <= 100
                    && a.iter()
                        .all(|c| c.as_str().is_some_and(|c| utf16(c) <= 500))
            }),
            "aiProvider" => s.is_some_and(|s| Provider::parse(s).is_some()),
            "aiBaseUrl" => s.is_some_and(|s| utf16(s) <= 1000),
            "aiKeyRequired" | "aiEnabled" | "sound" | "startAtLogin" | "paused" => v.is_boolean(),
            "assistantMode" => s.is_some_and(|s| s == "ai" || s == "manual"),
            "defaultAccountId" => s.is_some_and(|s| utf16(s) <= 300),
            "meetingLead" => int_in(0.0, 40320.0),
            "pollMinutes" => int_in(2.0, 5.0),
            "skin" => s.is_some_and(|s| s == "ginger" || s == "midnight"),
            "quietStart" | "quietEnd" => s.is_some_and(|s| QUIET.is_match(s)),
            _ => false,
        };
        if !ok {
            return Err(if key == "hotkey" && s.is_some() {
                Failure::msg("Use modifier keys plus a letter, number, Space or function key.")
            } else {
                invalid()
            });
        }
        out.insert(key.clone(), v.clone());
    }
    Ok(out)
}

/// `secretSchema` (strict).
fn validate_secrets(value: &Value) -> Result<(Option<String>, Option<String>)> {
    let o = match value {
        Value::Null => return Ok((None, None)),
        Value::Object(o) => o,
        _ => return Err(invalid()),
    };
    let mut api_key = None;
    let mut client_secret = None;
    for (k, v) in o {
        let s = v
            .as_str()
            .filter(|s| utf16(s) <= 1000)
            .ok_or_else(invalid)?;
        match k.as_str() {
            "apiKey" => api_key = Some(s.to_string()),
            "clientSecret" => client_secret = Some(s.to_string()),
            _ => return Err(invalid()),
        }
    }
    Ok((api_key, client_secret))
}

fn apply_patch(settings: &mut Settings, patch: &Map<String, Value>) {
    let mut value = serde_json::to_value(&*settings).unwrap_or_default();
    for (k, v) in patch {
        value[k] = v.clone();
    }
    if let Ok(next) = serde_json::from_value(value) {
        *settings = next;
    }
}

fn pet_ids(c: &PetCalendars) -> impl Iterator<Item = &String> {
    [&c.task, &c.date, &c.reminder].into_iter().flatten()
}

fn complete(c: &PetCalendars) -> bool {
    c.task.is_some() && c.date.is_some() && c.reminder.is_some()
}

fn set_category(c: &mut PetCalendars, category: &str, value: String) {
    match category {
        "task" => c.task = Some(value),
        "date" => c.date = Some(value),
        _ => c.reminder = Some(value),
    }
}

fn get_category<'a>(c: &'a PetCalendars, category: &str) -> &'a Option<String> {
    match category {
        "task" => &c.task,
        "date" => &c.date,
        _ => &c.reminder,
    }
}

impl App {
    pub fn new(
        store: Store,
        fx: Arc<dyn Effects>,
        transport: Arc<dyn Transport>,
        oauth: OAuthDefaults,
        google: Box<dyn Google>,
        smoke: bool,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak: &Weak<App>| {
            let default_weak = weak.clone();
            let router = Arc::new(AccountRouter::new(Box::new(move || {
                default_weak
                    .upgrade()
                    .map(|a| a.settings().default_account_id)
                    .unwrap_or_default()
            })));
            let fired = store.fired().clone();
            let refresh = |w: Weak<App>| -> crate::calendar::manual::Refresh {
                Arc::new(move || {
                    let w = w.clone();
                    Box::pin(async move {
                        match w.upgrade() {
                            Some(app) => app.sync(true).await,
                            None => Ok(()),
                        }
                    })
                })
            };
            let (w1, w2, w3, w4, w5, w6) = (
                weak.clone(),
                weak.clone(),
                weak.clone(),
                weak.clone(),
                weak.clone(),
                weak.clone(),
            );
            let router_for_controller = router.clone();
            let controller = Controller::new(
                Arc::new(move || Some(router_for_controller.clone() as Arc<dyn CalendarProvider>)),
                Arc::new(move |sentence, context| {
                    let w = w1.clone();
                    Box::pin(async move {
                        let app = w
                            .upgrade()
                            .ok_or_else(|| Failure::msg("MISO is shutting down."))?;
                        let config = ai_config::ai_config(&app.settings());
                        let key = app.ai_key();
                        input::parse(
                            &config,
                            key.as_deref(),
                            app.transport.as_ref(),
                            &sentence,
                            context.as_ref(),
                        )
                        .await
                    })
                }),
                Arc::new(move || {
                    w2.upgrade()
                        .map(|a| a.settings().pet_calendars)
                        .unwrap_or_default()
                }),
                Arc::new(move || w3.upgrade().map(|a| a.selected()).unwrap_or_default()),
                refresh(weak.clone()),
            );
            let router_for_manual = router.clone();
            let manual = ManualService::new(
                Arc::new(move || Ok(router_for_manual.clone() as Arc<dyn CalendarProvider>)),
                Arc::new(move || {
                    w4.upgrade()
                        .map(|a| a.settings().accounts)
                        .unwrap_or_default()
                }),
                Arc::new(move || {
                    w5.upgrade()
                        .map(|a| a.calendars.lock().unwrap().clone())
                        .unwrap_or_default()
                }),
                refresh(w6),
            );
            App {
                me: weak.clone(),
                store: Mutex::new(store),
                router,
                fx,
                links: Mutex::default(),
                syncs: Mutex::default(),
                calendars: Mutex::default(),
                last_calendar_refresh: AtomicI64::new(0),
                status: Mutex::new("Connect Google Calendar to get started.".into()),
                setup_notice: Mutex::new(None),
                setup_notice_id: AtomicU64::new(0),
                pet_layout: Mutex::new(None),
                engine: Mutex::new(ReminderEngine::new(fired)),
                engine_wake: tokio::sync::Notify::new(),
                poll_reset: tokio::sync::Notify::new(),
                controller,
                manual,
                connecting: AtomicBool::new(false),
                calendar_writing: AtomicBool::new(false),
                testing_ai: AtomicBool::new(false),
                background_sync: AtomicBool::new(false),
                account_generation: AtomicU64::new(0),
                onboarding_sync_generation: AtomicI64::new(-1),
                sync_lock: tokio::sync::Mutex::new(()),
                transport,
                oauth,
                google,
                smoke,
            }
        })
    }

    pub fn settings(&self) -> Settings {
        self.store.lock().unwrap().settings().clone()
    }

    fn save(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        self.store
            .lock()
            .unwrap()
            .save(change)
            .map_err(|e| Failure::msg(e.to_string()))
    }

    fn set_secret(&self, name: &str, value: &str) -> Result<()> {
        self.store
            .lock()
            .unwrap()
            .set_secret(name, value)
            .map_err(|e| Failure::msg(e.to_string()))
    }

    fn secret(&self, name: &str) -> Option<String> {
        self.store.lock().unwrap().secret(name).map(String::from)
    }

    fn set_cache(&self, events: &[Value]) {
        let _ = self.store.lock().unwrap().set_cache(events);
    }

    fn cache(&self) -> Vec<Value> {
        self.store.lock().unwrap().cache().to_vec()
    }

    pub fn set_status(&self, value: impl Into<String>) {
        *self.status.lock().unwrap() = value.into();
    }

    fn oauth_client(&self) -> OAuthClient {
        OAuthClient::new(
            &self.settings().google_client_id,
            self.secret("googleClientSecret"),
        )
    }

    /// `aiKey()`, including the legacy `anthropicKey` fallback.
    pub fn ai_key(&self) -> Option<String> {
        let config = ai_config::ai_config(&self.settings());
        if config.base_url.is_empty() {
            return None;
        }
        let name = ai_config::ai_secret_name(&config).ok()?;
        self.secret(&name).or_else(|| {
            let official = config.provider == Provider::Anthropic
                && ai_config::normalize_base_url(&config.base_url)
                    .ok()
                    .as_deref()
                    == Some("https://api.anthropic.com/v1");
            if official {
                self.secret("anthropicKey")
            } else {
                None
            }
        })
    }

    fn fingerprint(&self) -> String {
        ai_config::config_fingerprint(
            &ai_config::ai_config(&self.settings()),
            self.ai_key().as_deref(),
        )
    }

    pub fn ai_verified(&self) -> bool {
        let value = self.fingerprint();
        !value.is_empty() && self.settings().ai_validation_fingerprint == value
    }

    pub fn setup_ready(&self) -> bool {
        let store = self.store.lock().unwrap();
        store.settings().accounts.iter().any(|a| {
            store
                .secret(&format!("googleRefreshToken:{}", a.id))
                .is_some()
                && complete(&a.pet_calendars)
        })
    }

    pub fn onboarding_complete(&self) -> bool {
        self.setup_ready() && self.settings().onboarding_completed
    }

    fn selected(&self) -> Vec<CalendarInfo> {
        let settings = self.settings();
        let ids: BTreeSet<&String> = settings
            .selected_calendars
            .iter()
            .chain(
                settings
                    .accounts
                    .iter()
                    .flat_map(|a| pet_ids(&a.pet_calendars)),
            )
            .collect();
        self.calendars
            .lock()
            .unwrap()
            .iter()
            .filter(|c| ids.contains(&c.id))
            .cloned()
            .collect()
    }

    fn agenda(&self) -> Vec<Value> {
        let zone = time::local_zone_name();
        let now = time::now_millis();
        let today = time::start_of_day(
            time::now_in(time::zone(&zone)).date_naive(),
            time::zone(&zone),
        )
        .map(|d| d.timestamp_millis())
        .unwrap_or(0);
        let mut items: Vec<(i64, Value)> = self
            .cache()
            .into_iter()
            .filter_map(|e| event_start(&e, &zone).map(|s| (s, e)))
            .filter(|(s, _)| *s >= today && *s < now + 7 * 86_400_000)
            .collect();
        items.sort_by_key(|(s, _)| *s);
        items.into_iter().take(100).map(|(_, e)| e).collect()
    }

    pub fn snapshot(&self) -> Value {
        let settings = self.settings();
        let default_client = self.oauth.client_id.clone();
        let using_default =
            !default_client.is_empty() && settings.google_client_id == default_client;
        let statuses = self.router.statuses(&settings.accounts);
        let mut shown = serde_json::to_value(&settings).unwrap_or_default();
        if using_default {
            shown["googleClientId"] = json!("");
        }
        let mut snapshot = json!({
            "panelOpen": self.fx.panels_visible(),
            "settings": shown,
            "usingDefaultOAuth": using_default,
            "defaultOAuthAvailable": default_client.ends_with(".apps.googleusercontent.com"),
            "connected": statuses.iter().any(|a| a.connected),
            "accounts": statuses,
            "oauthConfigured": settings.google_client_id.ends_with(".apps.googleusercontent.com"),
            "hasApiKey": self.ai_key().is_some(),
            "hasClientSecret": self.secret("googleClientSecret").is_some(),
            "aiVerified": self.ai_verified(),
            "setupReady": self.setup_ready(),
            "calendars": *self.calendars.lock().unwrap(),
            "upcoming": self.agenda(),
            "status": *self.status.lock().unwrap(),
        });
        if let Some(notice) = self.setup_notice.lock().unwrap().clone() {
            snapshot["setupNotice"] = notice;
        }
        if let Some(layout) = self.pet_layout.lock().unwrap().clone() {
            snapshot["petLayout"] = json!(layout);
        }
        snapshot
    }

    pub fn publish(&self) {
        self.fx.publish(&self.snapshot());
    }

    pub fn reply(&self, value: Value) {
        if self.onboarding_complete() {
            self.fx.reply(&value);
        }
    }

    fn notice(&self, title: &str, message: &str) {
        let id = self.setup_notice_id.fetch_add(1, Ordering::SeqCst) + 1;
        *self.setup_notice.lock().unwrap() =
            Some(json!({ "id": id, "title": title, "message": message }));
    }

    pub fn open_setup(&self) {
        self.fx.open_setup();
        self.publish();
    }

    pub fn open_settings(&self) {
        if !self.smoke && !self.onboarding_complete() {
            self.open_setup();
            return;
        }
        self.fx.open_settings(self.onboarding_complete());
        self.publish();
    }

    pub fn show_pet(&self) {
        if !self.onboarding_complete() {
            self.open_setup();
            return;
        }
        if self.fx.setup_open() {
            self.fx.focus_setup();
            return;
        }
        self.fx.show_pet();
        self.rebuild_engine(true);
        self.fx.refresh_tray();
        self.publish();
    }

    // ----- reminders -----

    fn effective_settings(&self) -> Settings {
        let mut s = self.settings();
        s.paused = s.paused || !self.setup_ready() || self.fx.setup_open();
        s
    }

    fn deliver(&self, reminder: &Reminder) {
        if !self.onboarding_complete() {
            return;
        }
        let missed = reminder.missed;
        self.reply(json!({
            "text": format!("{}: {}", if missed { "Missed reminder" } else { "Time for" }, reminder.title),
            "state": "alert",
            "reminder": reminder,
        }));
        let body = format!("{}{}", if missed { "Missed: " } else { "" }, reminder.title);
        self.fx.notify("MISO", &body, !self.settings().sound);
    }

    fn handle_tick(&self, tick: Tick, wake: bool) -> i64 {
        if tick.fired_changed {
            let fired = self.engine.lock().unwrap().fired().clone();
            let _ = self.store.lock().unwrap().set_fired(fired);
        }
        for reminder in &tick.deliveries {
            self.deliver(reminder);
        }
        if wake {
            self.engine_wake.notify_one();
        }
        tick.next_delay
    }

    pub fn rebuild_engine(&self, wake: bool) {
        let settings = self.effective_settings();
        let cache = self.cache();
        let tick = self.engine.lock().unwrap().rebuild(
            &cache,
            &settings,
            &time::local_zone_name(),
            time::now_millis(),
        );
        self.handle_tick(tick, wake);
    }

    /// One engine step; returns milliseconds until the next.
    pub fn tick_engine(&self) -> i64 {
        let settings = self.effective_settings();
        let tick = self.engine.lock().unwrap().tick(
            &settings,
            &time::local_zone_name(),
            time::now_millis(),
        );
        self.handle_tick(tick, false)
    }

    // ----- Google -----

    fn link(&self, account: &GoogleAccount) -> Linked {
        if let Some(l) = self.links.lock().unwrap().get(&account.id) {
            return l.clone();
        }
        let linked = self.google.link(
            self.oauth_client(),
            self.secret(&format!("googleRefreshToken:{}", account.id)),
        );
        self.watch_tokens(&account.id, &linked);
        self.links
            .lock()
            .unwrap()
            .insert(account.id.clone(), linked.clone());
        self.router
            .add(&account.id, &account.email, linked.provider.clone());
        linked
    }

    /// Save rotated refresh tokens while the account still exists.
    fn watch_tokens(&self, id: &str, linked: &Linked) {
        let Some(auth) = &linked.auth else { return };
        let weak = self.weak();
        let id = id.to_string();
        auth.set_on_refresh_token(Box::new(move |token| {
            if let Some(app) = weak.upgrade() {
                if app.settings().accounts.iter().any(|a| a.id == id) {
                    let _ = app.set_secret(&format!("googleRefreshToken:{id}"), token);
                }
            }
        }));
    }

    fn weak(&self) -> Weak<App> {
        self.me.clone()
    }

    fn stop_sync(&self, id: &str) {
        if let Some(s) = self.syncs.lock().unwrap().remove(id) {
            s.stop();
        }
    }

    /// `sync()`: serialized like Electron's `syncQueue`.
    pub async fn sync(&self, force: bool) -> Result<()> {
        let _queue = self.sync_lock.lock().await;
        self.perform_sync(force).await
    }

    async fn perform_sync(&self, force: bool) -> Result<()> {
        let settings = self.settings();
        if settings.accounts.is_empty() || self.router.is_empty() {
            return Ok(());
        }
        let stale =
            time::now_millis() - self.last_calendar_refresh.load(Ordering::SeqCst) > 15 * 60000;
        let disconnected = self
            .router
            .statuses(&settings.accounts)
            .iter()
            .any(|a| !a.connected);
        if force || self.calendars.lock().unwrap().is_empty() || stale || disconnected {
            let generation = self.account_generation.load(Ordering::SeqCst);
            let refreshed = self.router.list_calendars().await?;
            if generation != self.account_generation.load(Ordering::SeqCst) {
                return Ok(());
            }
            self.last_calendar_refresh
                .store(time::now_millis(), Ordering::SeqCst);
            let fresh: BTreeSet<Option<String>> =
                refreshed.iter().map(|c| c.account_id.clone()).collect();
            let mut calendars = self.calendars.lock().unwrap();
            let kept: Vec<CalendarInfo> = calendars
                .iter()
                .filter(|c| !fresh.contains(&c.account_id))
                .cloned()
                .collect();
            *calendars = refreshed.into_iter().chain(kept).collect();
        }
        let failed = AtomicU64::new(0);
        let merged = Mutex::new(self.cache());
        let selected = self.selected();
        map_limited(settings.accounts.clone(), 2, |account, _| {
            let (failed, merged, selected) = (&failed, &merged, &selected);
            async move {
                if !self.router.statuses(std::slice::from_ref(&account))[0].connected {
                    failed.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let service = {
                    let mut syncs = self.syncs.lock().unwrap();
                    syncs
                        .entry(account.id.clone())
                        .or_insert_with(|| {
                            let cached: Vec<Value> = merged
                                .lock()
                                .unwrap()
                                .iter()
                                .filter(|e| {
                                    text(e, &["calendarId"]).and_then(account_of).as_deref()
                                        == Some(&account.id)
                                })
                                .cloned()
                                .collect();
                            Arc::new(SyncService::new(
                                self.router.clone(),
                                cached,
                                Box::new(|_| {}),
                            ))
                        })
                        .clone()
                };
                let mine: Vec<CalendarInfo> = selected
                    .iter()
                    .filter(|c| c.account_id.as_deref() == Some(&account.id))
                    .cloned()
                    .collect();
                match service.run(&mine, force).await {
                    Ok(events) => {
                        let current = self.syncs.lock().unwrap().get(&account.id).cloned();
                        if !current.is_some_and(|c| Arc::ptr_eq(&c, &service)) {
                            return;
                        }
                        let mut m = merged.lock().unwrap();
                        m.retain(|e| {
                            text(e, &["calendarId"]).and_then(account_of).as_deref()
                                != Some(&account.id)
                        });
                        m.extend(events);
                    }
                    Err(_) => {
                        failed.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        })
        .await?;
        let settings = self.settings();
        let enabled: BTreeSet<String> = settings
            .selected_calendars
            .iter()
            .chain(
                settings
                    .accounts
                    .iter()
                    .flat_map(|a| pet_ids(&a.pet_calendars)),
            )
            .cloned()
            .collect();
        let cache: Vec<Value> = merged
            .into_inner()
            .unwrap()
            .into_iter()
            .filter(|e| text(e, &["calendarId"]).is_some_and(|c| enabled.contains(c)))
            .collect();
        self.set_cache(&cache);
        self.rebuild_engine(true);
        let failed = failed.load(Ordering::SeqCst);
        let status = if failed > 0 {
            format!(
                "{failed} account(s) could not sync. Cached reminders remain available. Check each account status for the cause."
            )
        } else {
            format!(
                "All accounts synced at {}",
                time::now_in(time::local_zone()).format("%I:%M %p")
            )
        };
        self.set_status(status.clone());
        self.publish();
        if failed > 0 {
            Err(Failure::msg(status))
        } else {
            Ok(())
        }
    }

    /// `initializeGoogle()`: link accounts, create missing pet calendars, sync.
    pub async fn initialize_google(&self, force: bool) -> Result<()> {
        let generation = self.account_generation.load(Ordering::SeqCst);
        let mut accounts = self.settings().accounts;
        for account in accounts.clone() {
            let linked = self.link(&account);
            let mut pets = account.pet_calendars.clone();
            let mut email = account.email.clone();
            if account.id == "legacy" && email == "Saved Google account" {
                if let Ok(list) = linked.provider.list_calendars().await {
                    if let Some(primary) = list.iter().find(|c| c.primary == Some(true)) {
                        email = primary.id.clone();
                        self.router
                            .add(&account.id, &email, linked.provider.clone());
                    }
                }
            }
            for category in CATEGORIES {
                if get_category(&pets, category).is_none() {
                    match linked
                        .provider
                        .ensure_calendar(category, &time::local_zone_name())
                        .await
                    {
                        Ok(raw) => {
                            set_category(&mut pets, category, scoped_calendar(&account.id, &raw))
                        }
                        Err(_) => break,
                    }
                }
            }
            if generation != self.account_generation.load(Ordering::SeqCst) {
                return Ok(());
            }
            for a in accounts.iter_mut().filter(|a| a.id == account.id) {
                a.email = email.clone();
                a.pet_calendars = pets.clone();
            }
            let snapshot = accounts.clone();
            self.save(|s| s.accounts = snapshot)?;
        }
        let settings = self.settings();
        let target = accounts
            .iter()
            .find(|a| a.id == settings.default_account_id)
            .or(accounts.first())
            .cloned();
        if let Some(target) = target {
            self.save(|s| {
                s.default_account_id = target.id.clone();
                s.pet_calendars = target.pet_calendars.clone();
            })?;
        }
        self.sync(force).await
    }

    /// Startup work before any window opens (index.ts `whenReady`).
    pub fn startup(&self) -> Result<()> {
        if !self.smoke {
            let mut store = self.store.lock().unwrap();
            crate::oauth_config::load(&mut store, &self.oauth)
                .map_err(|e| Failure::msg(e.to_string()))?;
        }
        // Move an unscoped single-account token to a "legacy" account.
        let settings = self.settings();
        if settings.accounts.is_empty() {
            if let Some(token) = self.secret("googleRefreshToken") {
                let id = "legacy";
                self.set_secret(&format!("googleRefreshToken:{id}"), &token)?;
                let mut pets = PetCalendars::default();
                for category in CATEGORIES {
                    if let Some(raw) = get_category(&settings.pet_calendars, category) {
                        set_category(&mut pets, category, scoped_calendar(id, raw));
                    }
                }
                let selected: Vec<String> = settings
                    .selected_calendars
                    .iter()
                    .map(|c| scoped_calendar(id, c))
                    .collect();
                self.save(|s| {
                    s.accounts = vec![GoogleAccount {
                        id: id.into(),
                        email: "Saved Google account".into(),
                        pet_calendars: pets.clone(),
                    }];
                    s.default_account_id = id.into();
                    s.pet_calendars = pets.clone();
                    s.selected_calendars = selected;
                })?;
                let cache: Vec<Value> = self
                    .cache()
                    .into_iter()
                    .map(|mut e| {
                        let raw = text(&e, &["calendarId"]).unwrap_or_default().to_string();
                        e["calendarId"] = json!(scoped_calendar(id, &raw));
                        e
                    })
                    .collect();
                self.set_cache(&cache);
                self.set_secret("googleRefreshToken", "")?;
            }
        }
        if let Err(e) = self.fx.set_hotkey(&self.settings().hotkey) {
            let _ = e;
            self.set_status(
                "Saved hotkey is unavailable. Click the cat or choose another hotkey in Settings.",
            );
        }
        Ok(())
    }

    fn busy_message(&self) -> bool {
        self.connecting.load(Ordering::SeqCst)
            || self.testing_ai.load(Ordering::SeqCst)
            || self.controller.is_busy()
            || self.calendar_writing.load(Ordering::SeqCst)
    }

    /// The saved key for a draft AI setup (`discover-ai`, `configure-ai`).
    fn draft_key(&self, config: &ai_config::AiConfig) -> Option<String> {
        let name = ai_config::ai_secret_name(config).ok()?;
        self.secret(&name).or_else(|| {
            let current = ai_config::ai_secret_name(&ai_config::ai_config(&self.settings())).ok();
            if current.as_deref() == Some(name.as_str()) {
                self.ai_key()
            } else {
                None
            }
        })
    }

    // ----- channels -----

    pub async fn dispatch(&self, channel: &str, args: Vec<Value>) -> Result<Value> {
        if GATED.contains(&channel) && !self.onboarding_complete() {
            self.open_setup();
            return Err(Failure::msg(
                "Connect Google and complete onboarding to use MISO.",
            ));
        }
        let result = self.route(channel, &args).await;
        if let Err(e) = &result {
            if e.is_credential() && (channel == "command" || channel == "choose") {
                let _ = self.save(|s| s.ai_validation_fingerprint.clear());
                self.open_settings();
                self.publish();
            }
        }
        result
    }

    async fn route(&self, channel: &str, args: &[Value]) -> Result<Value> {
        match channel {
            "snapshot" => Ok(self.snapshot()),
            "settings" => {
                self.open_settings();
                Ok(Value::Null)
            }
            "begin-quick" => {
                if !self.onboarding_complete() {
                    self.open_setup();
                    return Ok(json!(false));
                }
                if self.fx.panels_visible() {
                    return Ok(json!(false));
                }
                Ok(json!(self.fx.begin_quick()))
            }
            "end-quick" => {
                self.fx.end_quick();
                Ok(Value::Null)
            }
            "restore-default-oauth" => {
                if self.busy_message() {
                    return Err(Failure::msg(
                        "Finish the current operation before changing Google configuration.",
                    ));
                }
                if !self.settings().accounts.is_empty() {
                    return Err(Failure::msg(
                        "Remove connected accounts before switching Google configuration. Your Google events will remain intact.",
                    ));
                }
                if !self
                    .oauth
                    .client_id
                    .ends_with(".apps.googleusercontent.com")
                {
                    return Err(Failure::msg(
                        "This build does not include a default Google configuration.",
                    ));
                }
                self.set_secret("googleClientSecret", &self.oauth.client_secret)?;
                let id = self.oauth.client_id.clone();
                self.save(|s| s.google_client_id = id)?;
                self.publish();
                Ok(self.snapshot())
            }
            "help" => self.help(args).map(|_| Value::Null),
            "discover-ai" => {
                let (config, api_key) = models::setup_config(arg(args, 0).clone())?;
                let key = match api_key.filter(|k| !k.is_empty()) {
                    Some(k) => Some(ai_config::clean_api_key(&k)?),
                    None => self.draft_key(&config),
                };
                let found =
                    models::discover_models(&config, key.as_deref(), self.transport.as_ref())
                        .await?;
                let recommended = found.first().map(|m| m.id.clone()).unwrap_or_default();
                Ok(json!({ "models": found, "recommended": recommended }))
            }
            "configure-ai" => {
                if self.busy_message() {
                    return Err(Failure::msg(
                        "Finish the current operation before configuring AI.",
                    ));
                }
                let (config, api_key) = models::setup_config(arg(args, 0).clone())?;
                let _flag = raise(&self.testing_ai);
                let saved = self.draft_key(&config);
                let (config, key) = models::verify_ai_setup(
                    config,
                    api_key.as_deref(),
                    saved,
                    self.transport.as_ref(),
                )
                .await?;
                let fingerprint = ai_config::config_fingerprint(&config, key.as_deref());
                let name = ai_config::ai_secret_name(&config)?;
                self.store
                    .lock()
                    .unwrap()
                    .save_ai(
                        |s| {
                            s.ai_provider = config.provider.as_str().into();
                            s.ai_base_url = config.base_url.clone();
                            s.ai_key_required = config.key_required;
                            s.model = config.model.clone();
                            s.ai_enabled = true;
                            s.assistant_mode = "ai".into();
                            s.ai_validation_fingerprint = fingerprint;
                        },
                        &name,
                        key.as_deref(),
                    )
                    .map_err(|e| Failure::msg(e.to_string()))?;
                self.controller.clear();
                self.onboarding_sync_generation.store(-1, Ordering::SeqCst);
                self.publish();
                Ok(self.snapshot())
            }
            "test-ai" => {
                if self.testing_ai.load(Ordering::SeqCst) || self.controller.is_busy() {
                    return Err(Failure::msg("Wait for your current AI request to finish."));
                }
                let _flag = raise(&self.testing_ai);
                let before = self.fingerprint();
                if before.is_empty() {
                    return Err(Failure::credential(
                        "Enter your model, API URL and required API key first.",
                    ));
                }
                let config = ai_config::ai_config(&self.settings());
                let key = self.ai_key();
                input::parse(
                    &config,
                    key.as_deref(),
                    self.transport.as_ref(),
                    "Remind me to drink water tomorrow at 9am",
                    None,
                )
                .await?;
                if before != self.fingerprint() {
                    return Err(Failure::msg(
                        "AI settings changed during the test. Test the new configuration again.",
                    ));
                }
                self.save(|s| s.ai_validation_fingerprint = before)?;
                self.publish();
                Ok(self.snapshot())
            }
            "finish-setup" => {
                if !self.setup_ready() {
                    return Err(Failure::msg(
                        "Connect Google Calendar first. AI is optional.",
                    ));
                }
                if self.busy_message() {
                    return Err(Failure::msg(
                        "Finish the current operation before starting MISO.",
                    ));
                }
                if self.onboarding_sync_generation.load(Ordering::SeqCst)
                    != self.account_generation.load(Ordering::SeqCst) as i64
                {
                    return Err(Failure::msg(
                        "Sync your Google calendars before starting MISO.",
                    ));
                }
                if self.settings().ai_enabled && !self.ai_verified() {
                    return Err(Failure::msg(
                        "Test your AI model or continue without AI first.",
                    ));
                }
                self.save(|s| s.onboarding_completed = true)?;
                *self.setup_notice.lock().unwrap() = None;
                let snapshot = self.snapshot();
                let generation = self.account_generation.load(Ordering::SeqCst);
                let weak = self.weak();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    let Some(app) = weak.upgrade() else { return };
                    if generation != app.account_generation.load(Ordering::SeqCst)
                        || !app.onboarding_complete()
                    {
                        return;
                    }
                    app.fx.finish_setup_windows();
                    if !app.fx.setup_open() {
                        app.show_pet();
                    }
                    app.publish();
                });
                Ok(snapshot)
            }
            "command" => {
                let settings = self.settings();
                if self.calendar_writing.load(Ordering::SeqCst) {
                    return Err(Failure::msg("Finish the calendar change first."));
                }
                if !settings.ai_enabled {
                    return Err(Failure::msg(
                        "AI is optional and currently off. Use Add task / date in the calendar dashboard, or enable AI in Settings.",
                    ));
                }
                if settings.assistant_mode != "ai" {
                    return Err(Failure::msg(
                        "Switch to AI-assisted mode to use natural-language commands. User-assisted mode works without AI.",
                    ));
                }
                if !self.ai_verified() {
                    return Err(Failure::msg(
                        "Configure and test your AI model in Settings first. Calendars work without AI.",
                    ));
                }
                if !self.setup_ready() && !self.smoke {
                    self.open_setup();
                    return Err(Failure::msg("Connect Google Calendar first."));
                }
                if self.connecting.load(Ordering::SeqCst) {
                    return Err(Failure::msg(
                        "Finish Google sign-in before issuing commands.",
                    ));
                }
                let text = arg(args, 0)
                    .as_str()
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && utf16(t) <= 2000)
                    .ok_or_else(invalid)?;
                self.controller.command(text).await
            }
            "choose" => {
                if self.calendar_writing.load(Ordering::SeqCst) || !self.settings().ai_enabled {
                    return Err(Failure::msg("This AI action is unavailable."));
                }
                if self.connecting.load(Ordering::SeqCst) {
                    return Err(Failure::msg(
                        "Finish Google sign-in before issuing commands.",
                    ));
                }
                let id = string_arg(args, 0, 0, 30)?;
                self.controller.choose(&id).await
            }
            "sync" => {
                // Only an explicitly completed sync unlocks Start MISO.
                self.onboarding_sync_generation.store(-1, Ordering::SeqCst);
                let generation = self.account_generation.load(Ordering::SeqCst);
                if self.smoke {
                    self.sync(true).await?
                } else {
                    self.initialize_google(true).await?
                }
                if generation != self.account_generation.load(Ordering::SeqCst)
                    || !self.setup_ready()
                {
                    return Err(Failure::msg(
                        "Reconnect Google, then complete calendar sync before starting MISO.",
                    ));
                }
                self.onboarding_sync_generation
                    .store(generation as i64, Ordering::SeqCst);
                Ok(self.snapshot())
            }
            "save" => self.save_settings(args).await,
            "connect" => self.connect().await,
            "disconnect" => Err(Failure::msg(
                "Use Remove next to the specific account you want to disconnect. Other accounts will stay connected.",
            )),
            "remove-account" => self.remove_account(args).await,
            "reset-setup" => self.reset_setup().await,
            "create-manual" => {
                if self.connecting.load(Ordering::SeqCst)
                    || self.controller.is_busy()
                    || self.calendar_writing.load(Ordering::SeqCst)
                {
                    return Err(Failure::msg("Finish the current operation first."));
                }
                let _flag = raise(&self.calendar_writing);
                let message = self.manual.create(arg(args, 0).clone()).await?;
                self.publish();
                self.reply(json!({ "text": format!("aye aye boss\n{message}"), "state": "wink" }));
                Ok(operation(message, self.snapshot()))
            }
            "get-calendar-event" => self.read_event(args).await,
            "open-calendar-event" => {
                let event = self.read_event(args).await?;
                let link = text(&event, &["htmlLink"]).ok_or_else(|| {
                    Failure::msg("Google did not provide an event link. Open Google Calendar to locate this event.")
                })?;
                let url = safe_calendar_link(link)?;
                self.fx.open_url(&url)?;
                Ok(Value::Null)
            }
            "preview-edit" => {
                let calendar = string_arg(args, 0, 0, 600)?;
                let event = string_arg(args, 1, 0, 1000)?;
                self.manual
                    .preview_edit(&calendar, &event, arg(args, 2).clone())
                    .await
            }
            "cancel-edit" => {
                self.manual.cancel_edit(&uuid_arg(args, 0)?);
                Ok(Value::Null)
            }
            "confirm-edit" | "confirm-delete" => {
                if self.connecting.load(Ordering::SeqCst)
                    || self.controller.is_busy()
                    || self.calendar_writing.load(Ordering::SeqCst)
                {
                    return Err(Failure::msg("Finish the current operation first."));
                }
                let _flag = raise(&self.calendar_writing);
                let ticket = uuid_arg(args, 0)?;
                let message = if channel == "confirm-edit" {
                    self.manual.confirm_edit(&ticket).await?
                } else {
                    self.manual.confirm(&ticket).await?
                };
                self.publish();
                Ok(operation(message, self.snapshot()))
            }
            "preview-delete" => {
                let calendar = string_arg(args, 0, 0, 600)?;
                let event = string_arg(args, 1, 0, 1000)?;
                let scope = arg(args, 2)
                    .as_str()
                    .filter(|s| *s == "instance" || *s == "series")
                    .ok_or_else(invalid)?;
                self.manual.preview(&calendar, &event, scope).await
            }
            "cancel-delete" => {
                self.manual.cancel(&uuid_arg(args, 0)?);
                Ok(Value::Null)
            }
            "snooze" => {
                let key = string_arg(args, 0, 0, 2000)?;
                let minutes = arg(args, 1).as_f64().ok_or_else(invalid)?;
                if minutes.fract() != 0.0 {
                    return Err(Failure::msg("Choose a 5, 15 or 60 minute snooze."));
                }
                self.engine
                    .lock()
                    .unwrap()
                    .snooze(&key, minutes as i64, time::now_millis())?;
                self.engine_wake.notify_one();
                Ok(Value::Null)
            }
            "done" => {
                let key = string_arg(args, 0, 0, 2000)?;
                self.engine.lock().unwrap().done(&key);
                Ok(Value::Null)
            }
            other => Err(Failure::msg(format!("Unknown channel \"{other}\"."))),
        }
    }

    fn help(&self, args: &[Value]) -> Result<()> {
        let topic = arg(args, 0).as_str().ok_or_else(invalid)?;
        let url = match topic {
            "website" => "https://miso.abirmahanta.in/".to_string(),
            "privacy" => "https://miso.abirmahanta.in/privacy-policy".to_string(),
            "terms" => "https://miso.abirmahanta.in/terms-of-service".to_string(),
            "google" => "https://console.cloud.google.com/apis/credentials".to_string(),
            "google-calendar" => {
                static PROJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)-").unwrap());
                let id = self.settings().google_client_id;
                let project = PROJECT
                    .captures(&id)
                    .map(|c| format!("?project={}", &c[1]))
                    .unwrap_or_default();
                format!(
                    "https://console.cloud.google.com/apis/library/calendar-json.googleapis.com{project}"
                )
            }
            "ai" => {
                let fallback = self.settings().ai_provider;
                let which = match arg(args, 1) {
                    Value::Null => fallback,
                    Value::String(s) => s.clone(),
                    _ => return Err(invalid()),
                };
                match Provider::parse(&which).ok_or_else(invalid)? {
                    Provider::Anthropic => "https://console.anthropic.com/",
                    Provider::Gemini => "https://aistudio.google.com/apikey",
                    Provider::Openai => "https://platform.openai.com/api-keys",
                    Provider::Ollama => "https://ollama.com/",
                    Provider::Compatible => {
                        "https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create"
                    }
                }
                .to_string()
            }
            _ => return Err(invalid()),
        };
        self.fx.open_url(&url)
    }

    async fn read_event(&self, args: &[Value]) -> Result<Value> {
        let calendar = string_arg(args, 0, 0, 600)?;
        if !self
            .calendars
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.id == calendar)
        {
            return Err(Failure::msg("This calendar is no longer connected."));
        }
        let event = string_arg(args, 1, 1, 1000)?;
        self.router.get_event(&calendar, &event).await
    }

    async fn save_settings(&self, args: &[Value]) -> Result<Value> {
        let patch = validate_patch(arg(args, 0))?;
        let (api_key, client_secret) = validate_secrets(arg(args, 1))?;
        if self.connecting.load(Ordering::SeqCst) {
            return Err(Failure::msg(
                "Finish Google sign-in before changing settings.",
            ));
        }
        if self.controller.is_busy() || self.calendar_writing.load(Ordering::SeqCst) {
            return Err(Failure::msg(
                "Finish your current command before changing settings.",
            ));
        }
        if self.testing_ai.load(Ordering::SeqCst) {
            return Err(Failure::msg(
                "Wait for the model connection test to finish.",
            ));
        }
        let current = self.settings();
        let client_changed = patch
            .get("googleClientId")
            .and_then(Value::as_str)
            .is_some_and(|id| id != current.google_client_id);
        if client_changed && !current.accounts.is_empty() {
            return Err(Failure::msg(
                "Remove connected accounts before changing the app’s OAuth client ID.",
            ));
        }
        if let Some(id) = patch.get("defaultAccountId").and_then(Value::as_str) {
            if !current.accounts.iter().any(|a| a.id == id) {
                return Err(Failure::msg("Choose one of your connected accounts."));
            }
        }
        let mut next = current.clone();
        apply_patch(&mut next, &patch);
        let next_config = ai_config::ai_config(&next);
        if next.ai_enabled && !next_config.base_url.is_empty() {
            ai_config::normalize_base_url(&next_config.base_url)?;
        }
        if let Some(key) = api_key {
            self.set_secret(
                &ai_config::ai_secret_name(&next_config)?,
                &ai_config::clean_api_key(&key)?,
            )?;
        }
        if let Some(secret) = client_secret {
            self.set_secret("googleClientSecret", secret.trim())?;
        } else if client_changed {
            self.set_secret("googleClientSecret", "")?;
        }
        if let Some(enabled) = patch.get("startAtLogin").and_then(Value::as_bool) {
            if enabled != current.start_at_login {
                self.fx.set_autostart(enabled)?;
            }
        }
        if let Some(hotkey) = patch.get("hotkey").and_then(Value::as_str) {
            if hotkey != current.hotkey {
                self.fx.set_hotkey(hotkey)?;
            }
        }
        self.save(|s| apply_patch(s, &patch))?;
        if patch.contains_key("aiEnabled") {
            self.onboarding_sync_generation.store(-1, Ordering::SeqCst);
        }
        let default_changed = patch
            .get("defaultAccountId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if patch.get("aiEnabled") == Some(&json!(false))
            || default_changed
            || patch.contains_key("assistantMode")
        {
            self.controller.clear();
        }
        self.poll_reset.notify_one();
        self.fx.refresh_tray();
        if default_changed {
            let id = patch["defaultAccountId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let pets = self
                .settings()
                .accounts
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.pet_calendars.clone());
            if let Some(pets) = pets {
                self.save(|s| s.pet_calendars = pets)?;
            }
        }
        let settings = self.settings();
        let watched: BTreeSet<&str> = settings
            .selected_calendars
            .iter()
            .chain(
                settings
                    .accounts
                    .iter()
                    .flat_map(|a| pet_ids(&a.pet_calendars)),
            )
            .map(String::as_str)
            .collect();
        let cache: Vec<Value> = self
            .cache()
            .into_iter()
            .filter(|e| text(e, &["calendarId"]).is_some_and(|c| watched.contains(c)))
            .collect();
        self.set_cache(&cache);
        self.rebuild_engine(true);
        if !self.syncs.lock().unwrap().is_empty() && patch.contains_key("selectedCalendars") {
            let _ = self.sync(true).await;
        }
        if !self.setup_ready() && !self.smoke {
            self.open_setup();
        }
        self.publish();
        Ok(self.snapshot())
    }

    async fn connect(&self) -> Result<Value> {
        if self.connecting.load(Ordering::SeqCst) {
            return Err(Failure::msg(
                "Google sign-in is already open in your browser.",
            ));
        }
        if self.controller.is_busy() || self.calendar_writing.load(Ordering::SeqCst) {
            return Err(Failure::msg(
                "Finish your current command before reconnecting.",
            ));
        }
        let result = {
            let _flag = raise(&self.connecting);
            self.connect_inner().await
        };
        if self.onboarding_complete() && !self.fx.setup_open() && !self.smoke {
            self.show_pet();
        }
        self.publish();
        result
    }

    async fn connect_inner(&self) -> Result<Value> {
        let auth = self
            .google
            .sign_in(self.oauth_client(), self.fx.clone())
            .await?;
        *self.setup_notice.lock().unwrap() = None;
        let settings = self.settings();
        let existing = settings.accounts.iter().find(|a| a.id == auth.id).cloned();
        let legacy = settings
            .accounts
            .iter()
            .find(|a| a.id == "legacy" && a.email == auth.email)
            .cloned();
        if let Some(legacy) = &legacy {
            let remap = |id: &str| match unpack_calendar(id) {
                Ok((account, raw)) if account == legacy.id => scoped_calendar(&auth.id, &raw),
                _ => id.to_string(),
            };
            let selected: Vec<String> = settings
                .selected_calendars
                .iter()
                .map(|c| remap(c))
                .collect();
            self.save(|s| s.selected_calendars = selected)?;
            let cache: Vec<Value> = self
                .cache()
                .into_iter()
                .map(|mut e| {
                    let id = remap(text(&e, &["calendarId"]).unwrap_or_default());
                    e["calendarId"] = json!(id);
                    e
                })
                .collect();
            self.set_cache(&cache);
            self.stop_sync(&legacy.id);
            self.links.lock().unwrap().remove(&legacy.id);
            self.router.remove(&legacy.id);
            self.set_secret(&format!("googleRefreshToken:{}", legacy.id), "")?;
        }
        self.set_secret(
            &format!("googleRefreshToken:{}", auth.id),
            &auth.refresh_token,
        )?;
        self.watch_tokens(&auth.id, &auth.linked);
        let pets = match (&existing, &legacy) {
            (Some(e), _) => e.pet_calendars.clone(),
            (None, Some(l)) => {
                let mut p = PetCalendars::default();
                for category in CATEGORIES {
                    if let Some(id) = get_category(&l.pet_calendars, category) {
                        if let Ok((_, raw)) = unpack_calendar(id) {
                            set_category(&mut p, category, scoped_calendar(&auth.id, &raw));
                        }
                    }
                }
                p
            }
            _ => PetCalendars::default(),
        };
        let account = GoogleAccount {
            id: auth.id.clone(),
            email: auth.email.clone(),
            pet_calendars: pets,
        };
        let legacy_id = legacy.as_ref().map(|l| l.id.clone());
        self.save(|s| {
            s.accounts
                .retain(|a| a.id != auth.id && Some(&a.id) != legacy_id.as_ref());
            s.accounts.push(account);
            if s.default_account_id.is_empty() || Some(&s.default_account_id) == legacy_id.as_ref()
            {
                s.default_account_id = auth.id.clone();
            }
        })?;
        self.links
            .lock()
            .unwrap()
            .insert(auth.id.clone(), auth.linked.clone());
        self.router
            .add(&auth.id, &auth.email, auth.linked.provider.clone());
        self.stop_sync(&auth.id);
        self.controller.clear();
        let partial = self.initialize_google(true).await.is_err();
        let settings = self.settings();
        let configured = settings
            .accounts
            .iter()
            .find(|a| a.id == auth.id)
            .map(|a| complete(&a.pet_calendars))
            .unwrap_or(false);
        let mut status = format!(
            "Signed in as {}. {} account(s) connected. {}",
            auth.email,
            settings.accounts.len(),
            if partial {
                "Some calendars could not sync; check account status and retry sync."
            } else {
                "Calendars synced."
            }
        );
        if !configured {
            status += " This account’s MISO calendars still need setup; sign in again to retry.";
        }
        self.set_status(status);
        self.publish();
        Ok(self.snapshot())
    }

    async fn remove_account(&self, args: &[Value]) -> Result<Value> {
        let id = string_arg(args, 0, 1, 300)?;
        if self.busy_message() {
            return Err(Failure::msg(
                "Finish the current operation before removing an account.",
            ));
        }
        let settings = self.settings();
        let account = settings
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| Failure::msg("This account was already removed."))?;
        let _flag = raise(&self.calendar_writing);
        let auth = self
            .links
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|l| l.auth.clone())
            .or_else(|| {
                self.secret(&format!("googleRefreshToken:{id}"))
                    .map(|t| Arc::new(GoogleAuth::new(self.oauth_client(), Some(t), None)))
            });
        self.account_generation.fetch_add(1, Ordering::SeqCst);
        self.onboarding_sync_generation.store(-1, Ordering::SeqCst);
        self.stop_sync(&id);
        self.links.lock().unwrap().remove(&id);
        self.router.remove(&id);
        self.calendars
            .lock()
            .unwrap()
            .retain(|c| c.account_id.as_deref() != Some(&id));
        self.controller.clear();
        self.manual.clear();
        self.set_secret(&format!("googleRefreshToken:{id}"), "")?;
        let accounts: Vec<GoogleAccount> = settings
            .accounts
            .iter()
            .filter(|a| a.id != id)
            .cloned()
            .collect();
        let default = accounts
            .iter()
            .find(|a| a.id == settings.default_account_id)
            .or(accounts.first())
            .cloned();
        let remaining = !accounts.is_empty();
        self.save(|s| {
            s.accounts = accounts;
            s.onboarding_completed = remaining && s.onboarding_completed;
            s.default_account_id = default.as_ref().map(|a| a.id.clone()).unwrap_or_default();
            s.pet_calendars = default.map(|a| a.pet_calendars).unwrap_or_default();
            s.selected_calendars
                .retain(|c| account_of(c).as_deref() != Some(&id));
        })?;
        let cache: Vec<Value> = self
            .cache()
            .into_iter()
            .filter(|e| text(e, &["calendarId"]).and_then(account_of).as_deref() != Some(&id))
            .collect();
        self.set_cache(&cache);
        let mut message = format!(
            "Removed {} from MISO. Its Google calendars and events were kept.",
            account.email
        );
        if remaining {
            self.rebuild_engine(true);
            message += " Other accounts are unchanged.";
        } else {
            if self.engine.lock().unwrap().clear(true) {
                let _ = self.store.lock().unwrap().set_fired(Default::default());
            }
            message += " No Google accounts remain. Connect Google and complete onboarding to use MISO again.";
            self.set_status(message.clone());
            *self.setup_notice.lock().unwrap() = None;
            self.fx.refresh_tray();
            self.open_setup();
        }
        // The saved refresh token, bounded so a network failure cannot lock onboarding.
        let revoked = match auth {
            Some(a) => a.revoke().await.is_ok(),
            None => false,
        };
        if !revoked {
            message += " Local access was removed, but Google could not confirm revocation. You can remove MISO in Google account permissions.";
        }
        self.set_status(message.clone());
        if !remaining {
            self.notice("Google account removed", &message);
        }
        self.publish();
        Ok(operation(message, self.snapshot()))
    }

    async fn reset_setup(&self) -> Result<Value> {
        if self.busy_message() {
            return Err(Failure::msg(
                "Finish the current operation before resetting MISO.",
            ));
        }
        let _flag = raise(&self.calendar_writing);
        if self.settings().start_at_login {
            self.fx.set_autostart(false)?;
        }
        self.account_generation.fetch_add(1, Ordering::SeqCst);
        self.engine.lock().unwrap().clear(true);
        self.fx.hide_pet();
        self.controller.clear();
        self.manual.clear();
        for (_, s) in self.syncs.lock().unwrap().drain() {
            s.stop();
        }
        self.links.lock().unwrap().clear();
        for a in self.settings().accounts {
            self.router.remove(&a.id);
        }
        self.calendars.lock().unwrap().clear();
        self.store
            .lock()
            .unwrap()
            .reset_personal_data()
            .map_err(|e| Failure::msg(e.to_string()))?;
        let hotkey = self.settings().hotkey;
        let _ = self.fx.set_hotkey(&hotkey);
        self.poll_reset.notify_one();
        self.fx.refresh_tray();
        let status = "MISO reset. All local accounts, AI keys, cached reminders and personal preferences were cleared. Google calendars and events were kept. Continue with Google to reconnect.";
        self.set_status(status);
        self.notice("MISO reset", status);
        self.open_setup();
        self.publish();
        Ok(operation(status.into(), self.snapshot()))
    }

    /// Background refresh (`polling()` tick); skipped while one is running.
    pub async fn background_refresh(&self) {
        if self.background_sync.swap(true, Ordering::SeqCst) {
            return;
        }
        let _flag = Flag(&self.background_sync);
        let _ = self.initialize_google(false).await;
    }

    pub fn pet_message(&self, channel: &str, args: &[Value]) {
        if channel != "move" {
            return;
        }
        if let (Some(x), Some(y)) = (arg(args, 0).as_f64(), arg(args, 1).as_f64()) {
            if x.is_finite() && y.is_finite() {
                self.fx.place_pet(x, y);
            }
        }
    }

    /// Tray "Pause reminders".
    pub fn set_paused(&self, paused: bool) {
        let _ = self.save(|s| s.paused = paused);
        self.tick_engine();
        self.engine_wake.notify_one();
        self.publish();
    }

    /// Quit cleanup (`before-quit`).
    pub fn shutdown(&self) {
        for (_, s) in self.syncs.lock().unwrap().drain() {
            s.stop();
        }
    }

    /// Save the pet anchor (debounced by the caller).
    pub fn save_position(&self, x: f64, y: f64) {
        let _ = self.save(|s| s.position = Some(crate::settings::Position { x, y }));
    }
}

/// Synthetic Google for tests and debug `--mock-calendar` runs: never
/// touches the network or a real account.
#[cfg(any(test, debug_assertions))]
pub struct MockGoogle(pub Arc<crate::calendar::mock::MockProvider>);

#[cfg(any(test, debug_assertions))]
#[async_trait]
impl Google for MockGoogle {
    fn link(&self, _: OAuthClient, _: Option<String>) -> Linked {
        Linked {
            provider: self.0.clone(),
            auth: None,
        }
    }
    async fn sign_in(&self, _: OAuthClient, _: Arc<dyn Effects>) -> Result<NewAccount> {
        Ok(NewAccount {
            id: "synthetic".into(),
            email: "synthetic@example.test".into(),
            refresh_token: "synthetic-refresh".into(),
            linked: Linked {
                provider: self.0.clone(),
                auth: None,
            },
        })
    }
}

/// `open-calendar-event` link rule: Google Calendar over HTTPS only.
pub fn safe_calendar_link(link: &str) -> Result<String> {
    let bad = || Failure::msg("Google returned an unsupported calendar link.");
    let url = url::Url::parse(link).map_err(|_| bad())?;
    let path_ok = url.path() == "/calendar" || url.path().starts_with("/calendar/");
    if url.scheme() != "https"
        || !["calendar.google.com", "www.google.com"].contains(&url.host_str().unwrap_or(""))
        || !url.username().is_empty()
        || url.password().is_some()
        || !path_ok
    {
        return Err(bad());
    }
    Ok(url.to_string())
}

#[cfg(all(test, windows))]
pub mod tests {
    use super::*;
    use crate::calendar::mock::{Call, MockProvider};
    use crate::nlu::transport::HttpResponse;
    use crate::nlu::transport::tests::Script;
    use crate::profile::{LegacySource, Paths};

    #[derive(Default)]
    pub struct Recorder {
        pub calls: Mutex<Vec<String>>,
        pub published: Mutex<Vec<Value>>,
        pub replies: Mutex<Vec<Value>>,
        pub urls: Mutex<Vec<String>>,
        pub setup_open: AtomicBool,
        pub panels: AtomicBool,
        pub taken_hotkey: Mutex<String>,
    }

    impl Recorder {
        fn log(&self, s: &str) {
            self.calls.lock().unwrap().push(s.into());
        }
        pub fn saw(&self, s: &str) -> bool {
            self.calls.lock().unwrap().iter().any(|c| c == s)
        }
    }

    impl Effects for Recorder {
        fn publish(&self, snapshot: &Value) {
            self.published.lock().unwrap().push(snapshot.clone());
        }
        fn reply(&self, value: &Value) {
            self.replies.lock().unwrap().push(value.clone());
        }
        fn open_setup(&self) {
            self.log("open_setup");
            self.setup_open.store(true, Ordering::SeqCst);
        }
        fn open_settings(&self, _: bool) {
            self.log("open_settings");
        }
        fn show_pet(&self) {
            self.log("show_pet");
        }
        fn hide_pet(&self) {
            self.log("hide_pet");
        }
        fn pet_visible(&self) -> bool {
            false
        }
        fn panels_visible(&self) -> bool {
            self.panels.load(Ordering::SeqCst)
        }
        fn setup_open(&self) -> bool {
            self.setup_open.load(Ordering::SeqCst)
        }
        fn focus_setup(&self) {
            self.log("focus_setup");
        }
        fn finish_setup_windows(&self) {
            self.log("finish_setup_windows");
            self.setup_open.store(false, Ordering::SeqCst);
        }
        fn notify(&self, _: &str, body: &str, _: bool) {
            self.log(&format!("notify:{body}"));
        }
        fn open_url(&self, url: &str) -> Result<()> {
            self.urls.lock().unwrap().push(url.into());
            Ok(())
        }
        fn set_hotkey(&self, value: &str) -> Result<()> {
            if *self.taken_hotkey.lock().unwrap() == value {
                return Err(Failure::msg(
                    "This hotkey is unavailable or already in use. Choose another combination. Your previous hotkey was kept.",
                ));
            }
            self.log(&format!("hotkey:{value}"));
            Ok(())
        }
        fn set_autostart(&self, enabled: bool) -> Result<()> {
            self.log(&format!("autostart:{enabled}"));
            Ok(())
        }
        fn begin_quick(&self) -> bool {
            self.log("begin_quick");
            true
        }
        fn end_quick(&self) {
            self.log("end_quick");
        }
        fn place_pet(&self, x: f64, y: f64) {
            self.log(&format!("place:{x},{y}"));
        }
        fn refresh_tray(&self) {}
    }

    pub struct Fixture {
        pub app: Arc<App>,
        pub fx: Arc<Recorder>,
        pub provider: Arc<MockProvider>,
        pub dir: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub fn fixture(transport: Arc<dyn Transport>) -> Fixture {
        let dir = std::env::temp_dir().join(format!("miso-app-{}", uuid::Uuid::new_v4()));
        let store = Store::open(&Paths {
            legacy: None,
            legacy_source: LegacySource::Default,
            data: dir.clone(),
        })
        .unwrap();
        let fx = Arc::new(Recorder::default());
        let provider = Arc::new(MockProvider::sample());
        let oauth = OAuthDefaults {
            client_id: "1-default.apps.googleusercontent.com".into(),
            client_secret: "default-secret".into(),
        };
        let app = App::new(
            store,
            fx.clone(),
            transport,
            oauth,
            Box::new(MockGoogle(provider.clone())),
            false,
        );
        app.startup().unwrap();
        Fixture {
            app,
            fx,
            provider,
            dir,
        }
    }

    fn no_ai() -> Arc<dyn Transport> {
        Arc::new(Script::new(|_, _| Err(())))
    }

    /// Connect, sync and finish onboarding with the mock calendar.
    async fn onboard(f: &Fixture) {
        f.app.dispatch("connect", vec![]).await.unwrap();
        f.app.dispatch("sync", vec![]).await.unwrap();
        f.app.dispatch("finish-setup", vec![]).await.unwrap();
        assert!(f.app.onboarding_complete());
    }

    const INVOKE: [&str; 29] = [
        "begin-quick",
        "cancel-delete",
        "cancel-edit",
        "choose",
        "command",
        "configure-ai",
        "confirm-delete",
        "confirm-edit",
        "connect",
        "create-manual",
        "disconnect",
        "discover-ai",
        "done",
        "end-quick",
        "finish-setup",
        "get-calendar-event",
        "help",
        "open-calendar-event",
        "preview-delete",
        "preview-edit",
        "remove-account",
        "reset-setup",
        "restore-default-oauth",
        "save",
        "settings",
        "snapshot",
        "snooze",
        "sync",
        "test-ai",
    ];

    /// Every channel the bridge exposes is routed (none falls through).
    #[tokio::test]
    async fn every_bridge_channel_is_routed() {
        let bridge = include_str!("bridge.js");
        let found: BTreeSet<String> = Regex::new(r#"invoke\("([a-z-]+)""#)
            .unwrap()
            .captures_iter(bridge)
            .map(|c| c[1].to_string())
            .collect();
        assert_eq!(
            found,
            INVOKE
                .iter()
                .map(|s| s.to_string())
                .collect::<BTreeSet<_>>()
        );
        let f = fixture(no_ai());
        onboard(&f).await;
        for channel in INVOKE {
            if let Err(e) = f.app.dispatch(channel, vec![]).await {
                assert!(
                    !e.user_message().starts_with("Unknown channel"),
                    "{channel}"
                );
            }
        }
        let sends: BTreeSet<String> = Regex::new(r#"send\("([a-z-]+)""#)
            .unwrap()
            .captures_iter(bridge)
            .map(|c| c[1].to_string())
            .collect();
        assert_eq!(
            sends,
            ["dragging", "interactive", "move", "regions"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        );
    }

    /// Snapshot keys equal the `Snapshot` interface in src/shared/types.ts.
    #[tokio::test]
    async fn snapshot_has_every_renderer_field() {
        let types = include_str!("../../src/shared/types.ts");
        let body = types
            .split("export interface Snapshot {")
            .nth(1)
            .unwrap()
            .split("\n}")
            .next()
            .unwrap();
        let expected: BTreeSet<String> = Regex::new(r"(?m)^\s+([A-Za-z]+)\??:")
            .unwrap()
            .captures_iter(body)
            .map(|c| c[1].to_string())
            .collect();
        let f = fixture(no_ai());
        *f.app.pet_layout.lock().unwrap() = Some(PetLayout::default());
        f.app.notice("t", "m");
        let snapshot = f.app.snapshot();
        let actual: BTreeSet<String> = snapshot.as_object().unwrap().keys().cloned().collect();
        assert_eq!(actual, expected);
        let settings_keys: BTreeSet<String> = snapshot["settings"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let types_settings = types
            .split("export interface Settings {")
            .nth(1)
            .unwrap()
            .split("\n}")
            .next()
            .unwrap();
        let expected_settings: BTreeSet<String> = Regex::new(r"(?m)^\s+([A-Za-z]+)\??:")
            .unwrap()
            .captures_iter(types_settings)
            .map(|c| c[1].to_string())
            .filter(|k| k != "position")
            .collect();
        assert_eq!(settings_keys, expected_settings);
    }

    #[tokio::test]
    async fn gated_channels_open_setup_before_onboarding() {
        let f = fixture(no_ai());
        for channel in GATED {
            let e = f.app.dispatch(channel, vec![]).await.unwrap_err();
            assert!(
                e.user_message().contains("complete onboarding"),
                "{channel}"
            );
        }
        assert!(f.fx.saw("open_setup"));
        assert_eq!(
            f.provider
                .count(|c| matches!(c, Call::Create(..) | Call::Delete(..) | Call::Update(..))),
            0
        );
    }

    #[tokio::test]
    async fn default_oauth_is_loaded_and_masked() {
        let f = fixture(no_ai());
        let s = f.app.snapshot();
        assert_eq!(s["usingDefaultOAuth"], true);
        assert_eq!(s["settings"]["googleClientId"], "");
        assert_eq!(s["hasClientSecret"], true);
        assert_eq!(s["defaultOAuthAvailable"], true);
        assert_eq!(s["oauthConfigured"], true);
    }

    #[tokio::test]
    async fn onboarding_needs_an_explicit_sync_then_manual_create_works_without_ai() {
        let f = fixture(no_ai());
        f.app.dispatch("connect", vec![]).await.unwrap();
        assert!(f.app.setup_ready());
        let e = f.app.dispatch("finish-setup", vec![]).await.unwrap_err();
        assert!(e.user_message().contains("Sync your Google calendars"));
        f.app.dispatch("sync", vec![]).await.unwrap();
        f.app.dispatch("finish-setup", vec![]).await.unwrap();
        let account = f.app.settings().accounts[0].clone();
        assert_eq!(
            account.pet_calendars.task.as_deref(),
            Some("acct:synthetic:tasks")
        );
        let r = f
            .app
            .dispatch(
                "create-manual",
                vec![
                    json!({ "accountId": "synthetic", "category": "task", "title": "Synthetic task",
                    "start": "2099-01-01", "allDay": true, "yearly": false, "reminders": [0] }),
                ],
            )
            .await
            .unwrap();
        assert_eq!(r["success"], true);
        assert!(r["message"].as_str().unwrap().contains("Added"));
        assert_eq!(
            f.provider
                .count(|c| matches!(c, Call::Create(id, _) if id == "tasks")),
            1
        );
        let reply = f.fx.replies.lock().unwrap().last().cloned().unwrap();
        assert_eq!(reply["state"], "wink");
        let e = f
            .app
            .dispatch("command", vec![json!("dentist tomorrow")])
            .await
            .unwrap_err();
        assert!(e.user_message().contains("AI is optional"));
    }

    #[tokio::test]
    async fn edits_and_deletes_need_a_valid_ticket_and_confirmation() {
        let f = fixture(no_ai());
        onboard(&f).await;
        let calendar = "acct:synthetic:tasks";
        let preview = f
            .app
            .dispatch(
                "preview-delete",
                vec![json!(calendar), json!("event"), json!("instance")],
            )
            .await
            .unwrap();
        assert_eq!(f.provider.count(|c| matches!(c, Call::Delete(..))), 0);
        assert!(
            f.app
                .dispatch("confirm-delete", vec![json!("not-a-uuid")])
                .await
                .is_err()
        );
        assert!(
            f.app
                .dispatch(
                    "preview-delete",
                    vec![json!(calendar), json!("event"), json!("all")]
                )
                .await
                .is_err()
        );
        f.app
            .dispatch("confirm-delete", vec![preview["ticket"].clone()])
            .await
            .unwrap();
        assert_eq!(f.provider.count(|c| matches!(c, Call::Delete(..))), 1);
        let e = f
            .app
            .dispatch(
                "get-calendar-event",
                vec![json!("acct:other:x"), json!("event")],
            )
            .await
            .unwrap_err();
        assert!(e.user_message().contains("no longer connected"));
    }

    #[tokio::test]
    async fn save_is_strict_and_applies_side_effects() {
        let f = fixture(no_ai());
        assert!(
            f.app
                .dispatch("save", vec![json!({ "evil": 1 })])
                .await
                .is_err()
        );
        assert!(
            f.app
                .dispatch("save", vec![json!({ "pollMinutes": 9 })])
                .await
                .is_err()
        );
        assert!(
            f.app
                .dispatch("save", vec![json!({ "quietStart": "25:00" })])
                .await
                .is_err()
        );
        assert!(
            f.app
                .dispatch("save", vec![json!({}), json!({ "token": "x" })])
                .await
                .is_err()
        );
        let e = f
            .app
            .dispatch("save", vec![json!({ "hotkey": "Ctrl+Nope" })])
            .await
            .unwrap_err();
        assert!(e.user_message().contains("modifier keys"));
        *f.fx.taken_hotkey.lock().unwrap() = "Ctrl+Alt+K".into();
        assert!(
            f.app
                .dispatch("save", vec![json!({ "hotkey": "Ctrl+Alt+K" })])
                .await
                .is_err()
        );
        assert_eq!(f.app.settings().hotkey, "Ctrl+Alt+B");
        let s = f
            .app
            .dispatch("save", vec![json!({ "hotkey": "Ctrl+Alt+J", "model": "  gpt-x  ", "startAtLogin": true, "pollMinutes": 2 })])
            .await
            .unwrap();
        assert_eq!(s["settings"]["hotkey"], "Ctrl+Alt+J");
        assert_eq!(f.app.settings().model, "gpt-x");
        assert!(f.fx.saw("hotkey:Ctrl+Alt+J") && f.fx.saw("autostart:true"));
        assert!(
            f.app
                .dispatch("save", vec![json!({ "defaultAccountId": "missing" })])
                .await
                .is_err()
        );
        f.app
            .dispatch("save", vec![json!({}), json!({ "clientSecret": " s " })])
            .await
            .unwrap();
        assert_eq!(f.app.secret("googleClientSecret").as_deref(), Some("s"));
    }

    #[tokio::test]
    async fn ai_setup_is_verified_before_it_is_saved_and_credential_errors_reset_it() {
        let intent = json!({ "action": "create", "category": "reminder", "title": "Drink water", "start": "2030-01-01T09:00:00Z",
            "all_day": false, "recurrence": null, "reminders_minutes_before": [0], "target_query": "", "changes": {},
            "confidence": 0.99, "clarification_needed": null });
        let fail = Arc::new(AtomicBool::new(false));
        let f2 = fail.clone();
        let t = Arc::new(Script::new(move |_, _| {
            Ok(if f2.load(Ordering::SeqCst) {
                HttpResponse::json(401, &json!({}))
            } else {
                HttpResponse::json(
                    200,
                    &json!({ "choices": [{ "message": { "content": intent.to_string() } }] }),
                )
            })
        }));
        let f = fixture(t);
        onboard(&f).await;
        let draft = json!({ "provider": "compatible", "baseUrl": "https://example.test/v1", "keyRequired": true,
            "apiKey": "Bearer synthetic-key", "model": "m" });
        let s = f.app.dispatch("configure-ai", vec![draft]).await.unwrap();
        assert_eq!(s["aiVerified"], true);
        assert_eq!(s["hasApiKey"], true);
        assert_eq!(
            f.app
                .secret("ai:compatible:https://example.test/v1")
                .as_deref(),
            Some("synthetic-key")
        );
        assert!(!serde_json::to_string(&s).unwrap().contains("synthetic-key"));
        fail.store(true, Ordering::SeqCst);
        let e = f
            .app
            .dispatch("command", vec![json!("water tomorrow")])
            .await
            .unwrap_err();
        assert!(e.is_credential());
        assert!(!f.app.ai_verified());
        assert!(f.fx.saw("open_settings"));
    }

    #[tokio::test]
    async fn help_links_are_allowlisted() {
        let f = fixture(no_ai());
        f.app
            .dispatch("help", vec![json!("google-calendar")])
            .await
            .unwrap();
        f.app
            .dispatch("help", vec![json!("ai"), json!("gemini")])
            .await
            .unwrap();
        assert!(
            f.app
                .dispatch("help", vec![json!("https://evil.example")])
                .await
                .is_err()
        );
        assert!(
            f.app
                .dispatch("help", vec![json!("ai"), json!("evil")])
                .await
                .is_err()
        );
        let urls = f.fx.urls.lock().unwrap().clone();
        assert_eq!(
            urls[0],
            "https://console.cloud.google.com/apis/library/calendar-json.googleapis.com?project=1"
        );
        assert_eq!(urls[1], "https://aistudio.google.com/apikey");
    }

    #[test]
    fn calendar_links_must_be_google_calendar_over_https() {
        assert!(safe_calendar_link("https://www.google.com/calendar/event?eid=x").is_ok());
        assert!(safe_calendar_link("https://calendar.google.com/calendar").is_ok());
        for bad in [
            "http://www.google.com/calendar/event",
            "https://evil.example/calendar/",
            "https://u:p@www.google.com/calendar/",
            "https://www.google.com/calendarx",
            "javascript:alert(1)",
        ] {
            assert!(safe_calendar_link(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn remove_last_account_resets_onboarding_and_keeps_google_data() {
        let f = fixture(no_ai());
        onboard(&f).await;
        let r = f
            .app
            .dispatch("remove-account", vec![json!("synthetic")])
            .await
            .unwrap();
        let message = r["message"].as_str().unwrap();
        assert!(message.contains("No Google accounts remain"));
        assert!(message.contains("could not confirm revocation"));
        assert!(!f.app.settings().onboarding_completed);
        assert!(f.app.secret("googleRefreshToken:synthetic").is_none());
        assert_eq!(
            r["snapshot"]["setupNotice"]["title"],
            "Google account removed"
        );
        assert_eq!(f.provider.count(|c| matches!(c, Call::Delete(..))), 0);
        assert!(
            f.app
                .dispatch("remove-account", vec![json!("synthetic")])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn reset_clears_personal_data_but_keeps_the_oauth_client() {
        let f = fixture(no_ai());
        onboard(&f).await;
        let r = f.app.dispatch("reset-setup", vec![]).await.unwrap();
        assert_eq!(r["success"], true);
        assert!(f.app.settings().accounts.is_empty());
        assert_eq!(
            f.app.settings().google_client_id,
            "1-default.apps.googleusercontent.com"
        );
        assert!(f.fx.saw("hide_pet") && f.fx.saw("open_setup"));
    }

    #[tokio::test]
    async fn legacy_unscoped_token_becomes_a_legacy_account() {
        let dir = std::env::temp_dir().join(format!("miso-legacy-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open(&Paths {
            legacy: None,
            legacy_source: LegacySource::Default,
            data: dir.clone(),
        })
        .unwrap();
        store.set_secret("googleRefreshToken", "old").unwrap();
        store
            .save(|s| {
                s.pet_calendars = PetCalendars {
                    task: Some("t@x".into()),
                    date: Some("d".into()),
                    reminder: Some("r".into()),
                };
                s.selected_calendars = vec!["primary@x".into()];
            })
            .unwrap();
        store
            .set_cache(&[json!({ "id": "e", "calendarId": "t@x" })])
            .unwrap();
        let fx = Arc::new(Recorder::default());
        let app = App::new(
            store,
            fx,
            no_ai(),
            OAuthDefaults::default(),
            Box::new(MockGoogle(Arc::new(MockProvider::sample()))),
            false,
        );
        app.startup().unwrap();
        let s = app.settings();
        assert_eq!(s.accounts[0].id, "legacy");
        assert_eq!(
            s.accounts[0].pet_calendars.task.as_deref(),
            Some("acct:legacy:t%40x")
        );
        assert_eq!(s.selected_calendars, vec!["acct:legacy:primary%40x"]);
        assert_eq!(app.cache()[0]["calendarId"], "acct:legacy:t%40x");
        assert!(app.secret("googleRefreshToken").is_none());
        assert_eq!(
            app.secret("googleRefreshToken:legacy").as_deref(),
            Some("old")
        );
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn due_reminders_are_delivered_once_with_a_notification() {
        let f = fixture(no_ai());
        onboard(&f).await;
        let soon = time::to_iso(time::now_in(chrono_tz::UTC) + chrono::Duration::minutes(5));
        let event = json!({ "id": "r1", "calendarId": "acct:synthetic:tasks", "summary": "Synthetic meeting",
            "start": { "dateTime": soon } });
        f.app.set_cache(&[event]);
        f.app.rebuild_engine(false);
        f.app.rebuild_engine(false);
        let notes =
            f.fx.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("notify:"))
                .count();
        assert_eq!(notes, 1);
        let reply = f.fx.replies.lock().unwrap().last().cloned().unwrap();
        assert_eq!(reply["state"], "alert");
        let key = reply["reminder"]["key"].as_str().unwrap().to_string();
        f.app
            .dispatch("snooze", vec![json!(key), json!(5)])
            .await
            .unwrap();
        assert!(
            f.app
                .dispatch("snooze", vec![json!(key), json!(5)])
                .await
                .is_err()
        );
        assert!(!f.app.store.lock().unwrap().fired().is_empty());
    }
}
