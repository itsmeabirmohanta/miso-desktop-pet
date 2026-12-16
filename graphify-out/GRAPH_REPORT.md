# Graph Report - .  (2026-12-16)

## Corpus Check
- 134 files · ~96,411 words
- Verdict: corpus is large enough that graph structure adds value.

## Summary
- 1071 nodes · 1347 edges · 33 communities detected
- Extraction: 99% EXTRACTED · 1% INFERRED · 0% AMBIGUOUS · INFERRED: 14 edges (avg confidence: 0.89)
- Token cost: 0 input · 0 output

## Community Hubs (Navigation)
- [[_COMMUNITY_Windows and IPC Coordination|Windows and IPC Coordination]]
- [[_COMMUNITY_Google Provider and Error Handling|Google Provider and Error Handling]]
- [[_COMMUNITY_src-taurisrclib.rs|src-tauri/src/lib.rs]]
- [[_COMMUNITY_src-taurisrcapp.rs|src-tauri/src/app.rs]]
- [[_COMMUNITY_src-taurisrcnluinput.rs|src-tauri/src/nlu/input.rs]]
- [[_COMMUNITY_src-taurisrcapp.rs (6)|src-tauri/src/app.rs (6)]]
- [[_COMMUNITY_src-taurisrccalendarmod.rs|src-tauri/src/calendar/mod.rs]]
- [[_COMMUNITY_AI Discovery and Provider Services|AI Discovery and Provider Services]]
- [[_COMMUNITY_src-taurisrccalendargoogle.rs|src-tauri/src/calendar/google.rs]]
- [[_COMMUNITY_src-taurisrccalendarmanual.rs|src-tauri/src/calendar/manual.rs]]
- [[_COMMUNITY_src-taurisrcdesktop.rs|src-tauri/src/desktop.rs]]
- [[_COMMUNITY_src-taurisrcstore.rs|src-tauri/src/store.rs]]
- [[_COMMUNITY_Installer and Shipping Verification|Installer and Shipping Verification]]
- [[_COMMUNITY_src-taurisrccontroller.rs|src-tauri/src/controller.rs]]
- [[_COMMUNITY_src-taurisrcreminders.rs|src-tauri/src/reminders.rs]]
- [[_COMMUNITY_src-taurisrccalendaraccounts.rs|src-tauri/src/calendar/accounts.rs]]
- [[_COMMUNITY_Synchronization and Reminder Scheduling|Synchronization and Reminder Scheduling]]
- [[_COMMUNITY_src-taurisrcnluinput.rs (17)|src-tauri/src/nlu/input.rs (17)]]
- [[_COMMUNITY_src-taurisrcapp.rs (18)|src-tauri/src/app.rs (18)]]
- [[_COMMUNITY_Artwork and Typography|Artwork and Typography]]
- [[_COMMUNITY_src-taurisrcerror.rs|src-tauri/src/error.rs]]
- [[_COMMUNITY_src-taurisrcnluschema.rs|src-tauri/src/nlu/schema.rs]]
- [[_COMMUNITY_src-taurisrctime.rs|src-tauri/src/time.rs]]
- [[_COMMUNITY_src-taurisrcai_config.rs|src-tauri/src/ai_config.rs]]
- [[_COMMUNITY_src-taurisrclayout.rs|src-tauri/src/layout.rs]]
- [[_COMMUNITY_src-taurisrcvault.rs|src-tauri/src/vault.rs]]
- [[_COMMUNITY_src-taurisrcsync.rs|src-tauri/src/sync.rs]]
- [[_COMMUNITY_Account Calendar Routing|Account Calendar Routing]]
- [[_COMMUNITY_srcmainupdates.ts|src/main/updates.ts]]
- [[_COMMUNITY_Manual Calendar Confirmations|Manual Calendar Confirmations]]
- [[_COMMUNITY_src-taurisrcsettings.rs|src-tauri/src/settings.rs]]
- [[_COMMUNITY_AI Command Confirmation|AI Command Confirmation]]
- [[_COMMUNITY_srcmaincalendargoogle.ts|src/main/calendar/google.ts]]

## God Nodes (most connected - your core abstractions)
1. `App` - 53 edges
2. `Desktop` - 38 edges
3. `Installation and recovery guide` - 27 edges
4. `Recorder` - 22 edges
5. `MISO codebase overview` - 17 edges
6. `Package scripts and shipping configuration` - 17 edges
7. `Manual acceptance checklist` - 17 edges
8. `AccountRouter` - 17 edges
9. `Store` - 17 edges
10. `AccountCalendarProvider` - 15 edges

## Surprising Connections (you probably didn't know these)
- `MISO codebase overview` --documents_idle_pose_contract--> `IdlePoseCycle`  [INFERRED]
  README.md → src/renderer/idle-poses.ts
- `Deadline based reminder scheduling` --implemented_by--> `ReminderEngine`  [INFERRED]
  docs/OPTIMIZATION.md → src/main/sync/reminders.ts
- `Security boundaries and shipping requirements` --documents_pkce_loopback_auth--> `connectGoogle()`  [INFERRED]
  docs/SECURITY-AND-SHIPPING.md → src/main/calendar/auth.ts
- `MISO codebase overview` --documents_optional_ai_workflow--> `Paginated text-model discovery and ranking`  [EXTRACTED]
  README.md → src/main/nlu/models.ts
- `Package scripts and shipping configuration` --configures_matching_shortcut_identity--> `Windows AppUserModelID alignment`  [EXTRACTED]
  package.json → src/shared/brand.ts

## Communities

### Community 0 - "Windows and IPC Coordination"
Cohesion: 0.04
Nodes (44): Persisted AI-assisted and User-assisted workflows, Windows AppUserModelID alignment, connectGoogle(), GoogleSignInError, makeAuth(), Verified draft AI configuration, AI-created event receipt and confirmed manual edits, Onboarding gate for calendar actions (+36 more)

### Community 1 - "Google Provider and Error Handling"
Cohesion: 0.04
Nodes (10): createPayload(), Accessible confirmations and acknowledgements, setupPet(), calendarView(), setupDashboard(), choiceDialog(), confirmDialog(), resultDialog() (+2 more)

### Community 2 - "src-tauri/src/lib.rs"
Cohesion: 0.03
Nodes (11): DpapiError, OAuthDefaults, PetState, Rect, LegacySource, Paths, Updates, UpdateState (+3 more)

### Community 3 - "src-tauri/src/app.rs"
Cohesion: 0.04
Nodes (1): App

### Community 4 - "src-tauri/src/nlu/input.rs"
Cohesion: 0.04
Nodes (7): AiModel, AiSetupInput, HttpRequest, HttpResponse, ReqwestTransport, Script, Transport

### Community 5 - "src-tauri/src/app.rs (6)"
Cohesion: 0.04
Nodes (8): Effects, Fixture, Flag, Google, Linked, MockGoogle, NewAccount, RealGoogle

### Community 6 - "src-tauri/src/calendar/mod.rs"
Cohesion: 0.05
Nodes (6): Call, MockProvider, CalendarInfo, CalendarProvider, EventList, ListOptions

### Community 7 - "AI Discovery and Provider Services"
Cohesion: 0.07
Nodes (22): Sanitized AI service failure classification, Gemini thinking controls and shared interpretation deadline, Validated provider capability fallbacks, smoke(), Paginated text-model discovery and ranking, verifyAISetup(), AICredentialError, AIServiceError (+14 more)

### Community 8 - "src-tauri/src/calendar/google.rs"
Cohesion: 0.05
Nodes (4): GoogleAuth, GoogleProvider, OAuthClient, SignedIn

### Community 9 - "src-tauri/src/calendar/manual.rs"
Cohesion: 0.05
Nodes (6): EditInput, Fixture, ManualInput, ManualService, PendingDelete, PendingEdit

### Community 10 - "src-tauri/src/desktop.rs"
Cohesion: 0.05
Nodes (1): Desktop

### Community 11 - "src-tauri/src/store.rs"
Cohesion: 0.06
Nodes (3): Data, Store, StoreError

### Community 12 - "Installer and Shipping Verification"
Cohesion: 0.1
Nodes (24): Contributor graph-first onboarding, Agent architecture and verification instructions, Embedded PE metadata and icon auditing, Contributor workflow, Update manifest generator, Windows installer CI verification, Branded NSIS wizard resources, Eleven compiled installer upgrade scenarios (+16 more)

### Community 13 - "src-tauri/src/controller.rs"
Cohesion: 0.06
Nodes (4): Busy, Controller, Fixture, Pending

### Community 14 - "src-tauri/src/reminders.rs"
Cohesion: 0.06
Nodes (3): Reminder, ReminderEngine, Tick

### Community 15 - "src-tauri/src/calendar/accounts.rs"
Cohesion: 0.07
Nodes (3): AccountRouter, AccountStatus, Entry

### Community 16 - "Synchronization and Reminder Scheduling"
Cohesion: 0.09
Nodes (7): performSync(), Serialized incremental calendar synchronization, Sync and timer optimization review, Deadline based reminder scheduling, mapLimited(), ReminderEngine, SyncService

### Community 17 - "src-tauri/src/nlu/input.rs (17)"
Cohesion: 0.09
Nodes (1): Context

### Community 18 - "src-tauri/src/app.rs (18)"
Cohesion: 0.09
Nodes (1): Recorder

### Community 19 - "Artwork and Typography"
Cohesion: 0.12
Nodes (19): Generated artwork manifest, Artwork drop-in guide, Branding replacement guide, Baloo 2 headings font, Inter interface font, Bundled typography and font licenses, SIL Open Font License, Alert mascot artwork guide (+11 more)

### Community 20 - "src-tauri/src/error.rs"
Cohesion: 0.1
Nodes (2): Failure, GoogleError

### Community 21 - "src-tauri/src/nlu/schema.rs"
Cohesion: 0.1
Nodes (2): Changes, Intent

### Community 22 - "src-tauri/src/time.rs"
Cohesion: 0.1
Nodes (1): Iso

### Community 23 - "src-tauri/src/ai_config.rs"
Cohesion: 0.11
Nodes (3): AiConfig, Provider, ProviderInfo

### Community 24 - "src-tauri/src/layout.rs"
Cohesion: 0.11
Nodes (5): Area, PetLayout, Placement, Point, Workflow

### Community 25 - "src-tauri/src/vault.rs"
Cohesion: 0.12
Nodes (3): LegacyKey, LegacyVault, VaultError

### Community 26 - "src-tauri/src/sync.rs"
Cohesion: 0.13
Nodes (2): State, SyncService

### Community 27 - "Account Calendar Routing"
Cohesion: 0.14
Nodes (1): AccountCalendarProvider

### Community 28 - "src/main/updates.ts"
Cohesion: 0.15
Nodes (1): UpdateService

### Community 29 - "Manual Calendar Confirmations"
Cohesion: 0.18
Nodes (1): ManualCalendarService

### Community 30 - "src-tauri/src/settings.rs"
Cohesion: 0.18
Nodes (5): GoogleAccount, PetCalendars, Position, Settings, VaultData

### Community 31 - "AI Command Confirmation"
Cohesion: 0.22
Nodes (1): CommandController

### Community 32 - "src/main/calendar/google.ts"
Cohesion: 0.22
Nodes (1): GoogleCalendarProvider

## Knowledge Gaps
- **59 isolated node(s):** `Branding replacement guide`, `Alert mascot artwork guide`, `Happy mascot artwork guide`, `Idle mascot artwork guide`, `Sleep mascot artwork guide` (+54 more)
  These have ≤1 connection - possible missing edges or undocumented components.
- **Thin community `src-tauri/src/app.rs`** (53 nodes): `App`, `.agenda()`, `.ai_key()`, `.ai_verified()`, `.background_refresh()`, `.busy_message()`, `.cache()`, `.connect()`, `.connect_inner()`, `.deliver()`, `.dispatch()`, `.draft_key()`, `.effective_settings()`, `.fingerprint()`, `.handle_tick()`, `.help()`, `.initialize_google()`, `.link()`, `.new()`, `.notice()`, `.oauth_client()`, `.onboarding_complete()`, `.open_settings()`, `.open_setup()`, `.perform_sync()`, `.pet_message()`, `.publish()`, `.read_event()`, `.rebuild_engine()`, `.remove_account()`, `.reply()`, `.reset_setup()`, `.route()`, `.save()`, `.save_position()`, `.save_settings()`, `.secret()`, `.selected()`, `.set_cache()`, `.set_paused()`, `.set_secret()`, `.set_status()`, `.settings()`, `.setup_ready()`, `.show_pet()`, `.shutdown()`, `.snapshot()`, `.startup()`, `.stop_sync()`, `.sync()`, `.tick_engine()`, `.watch_tokens()`, `.weak()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/desktop.rs`** (38 nodes): `Desktop`, `.anchor()`, `.app()`, `.attach()`, `.begin_quick()`, `.close_popup()`, `.end_quick()`, `.finish_setup_windows()`, `.focus_setup()`, `.hide_pet()`, `.menu()`, `.new()`, `.notify()`, `.open_settings()`, `.open_setup()`, `.open_url()`, `.panel()`, `.panels_visible()`, `.pet_visible()`, `.place()`, `.place_pet()`, `.publish()`, `.quick_add()`, `.quit()`, `.recover_if_offscreen()`, `.refresh_tray()`, `.reply()`, `.save_position_later()`, `.send()`, `.set_autostart()`, `.set_hotkey()`, `.setup_open()`, `.show_pet()`, `.show_window()`, `.tray()`, `.visible()`, `.window()`, `.work_area()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/nlu/input.rs (17)`** (23 nodes): `assert_transport_object_safe()`, `config()`, `Context`, `endpoints_and_credentials_go_where_expected()`, `fenced_output_and_follow_up_context()`, `gemini_responses_within_the_90s_deadline_succeed()`, `intent_json()`, `locale()`, `negotiates_gemini_schema_json_mode_and_instructions()`, `official()`, `ok_script()`, `openai_roles_follow_the_model_family()`, `parse()`, `parses_and_validates_each_provider()`, `prompt_keeps_zone_date_math_and_time()`, `recovers_from_a_temporary_503_on_every_provider()`, `rejected_credentials_and_missing_keys()`, `removes_rejected_gemini_thinking_controls_but_keeps_schema()`, `response_for()`, `retries_an_unsupported_role_once_on_compatible_servers()`, `still_rejects_unsafe_output_after_a_fallback()`, `system_prompt()`, `input.rs`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/app.rs (18)`** (22 nodes): `Recorder`, `.begin_quick()`, `.end_quick()`, `.finish_setup_windows()`, `.focus_setup()`, `.hide_pet()`, `.log()`, `.notify()`, `.open_settings()`, `.open_setup()`, `.open_url()`, `.panels_visible()`, `.pet_visible()`, `.place_pet()`, `.publish()`, `.refresh_tray()`, `.reply()`, `.saw()`, `.set_autostart()`, `.set_hotkey()`, `.setup_open()`, `.show_pet()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/error.rs`** (21 nodes): `calendar_error_message()`, `calendar_errors_are_classified()`, `Failure`, `.ai()`, `.ai_code()`, `.credential()`, `.fmt()`, `.invalid_grant()`, `.is_credential()`, `.msg()`, `.status()`, `.user_message()`, `google()`, `GoogleError`, `rate_limited()`, `sign_in_error()`, `sign_in_errors_name_stage_and_code()`, `sign_in_message()`, `sign_in_text()`, `user_messages_never_echo_remote_detail()`, `error.rs`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/nlu/schema.rs`** (21 nodes): `accepts_valid_intents_and_code_fences()`, `base()`, `change_titles_are_trimmed_and_recurrence_can_be_cleared()`, `Changes`, `.is_empty()`, `enumeration()`, `int()`, `Intent`, `nullable()`, `offsets()`, `parse_intent()`, `rejects_unsafe_or_inconsistent_output()`, `sample()`, `schema_matches_electron_export()`, `string()`, `utf16_len()`, `valid_recurrence()`, `valid_start()`, `validate()`, `with()`, `schema.rs`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/time.rs`** (20 nodes): `time.rs`, `dst_gap_is_rejected_and_midnight_respects_zone()`, `in_zone()`, `is_date()`, `Iso`, `local_zone()`, `local_zone_name()`, `now_in()`, `now_millis()`, `offset_of()`, `parse_instant()`, `parse_iso()`, `parses_like_luxon()`, `plus_days()`, `plus_minutes()`, `plus_months()`, `start_of_day()`, `to_iso()`, `to_iso_date()`, `zone()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src-tauri/src/sync.rs`** (15 nodes): `calendars()`, `does_not_commit_after_stop()`, `list()`, `options()`, `retries_window_after_failed_fetch()`, `separates_change_feed_from_window_and_recovers_410()`, `service()`, `State`, `SyncService`, `.new()`, `.run()`, `.stop()`, `unchanged_polls_keep_the_cached_window()`, `window_events_carry_zone_and_default_offsets_and_skip_cancelled()`, `sync.rs`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Account Calendar Routing`** (14 nodes): `AccountCalendarProvider`, `.add()`, `.call()`, `.constructor()`, `.createEvent()`, `.deleteEvent()`, `.ensureCalendar()`, `.getEvent()`, `.listCalendars()`, `.listEvents()`, `.remove()`, `.statuses()`, `.updateEvent()`, `.wrap()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src/main/updates.ts`** (13 nodes): `UpdateService`, `.check()`, `.constructor()`, `.log()`, `.notify()`, `.pendingVersion()`, `.promptInstall()`, `.setState()`, `.start()`, `.status()`, `.stop()`, `updatesSupported()`, `updates.ts`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Manual Calendar Confirmations`** (11 nodes): `ManualCalendarService`, `.cancel()`, `.cancelEdit()`, `.clear()`, `.confirm()`, `.confirmEdit()`, `.constructor()`, `.create()`, `.finish()`, `.preview()`, `.previewEdit()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `AI Command Confirmation`** (9 nodes): `CommandController`, `.choose()`, `.clear()`, `.confirm()`, `.constructor()`, `.isBusy()`, `.label()`, `.refreshAfterWrite()`, `.select()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `src/main/calendar/google.ts`** (9 nodes): `GoogleCalendarProvider`, `.constructor()`, `.createEvent()`, `.deleteEvent()`, `.ensureCalendar()`, `.getEvent()`, `.listCalendars()`, `.listEvents()`, `.updateEvent()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `Tauri handoff fixture` connect `src-tauri/src/lib.rs` to `Installer and Shipping Verification`?**
  _High betweenness centrality (0.445) - this node is a cross-community bridge._
- **What connects `Branding replacement guide`, `Alert mascot artwork guide`, `Happy mascot artwork guide` to the rest of the system?**
  _59 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `Windows and IPC Coordination` be split into smaller, more focused modules?**
  _Cohesion score 0.04 - nodes in this community are weakly interconnected._
- **Should `Google Provider and Error Handling` be split into smaller, more focused modules?**
  _Cohesion score 0.04 - nodes in this community are weakly interconnected._
- **Should `src-tauri/src/lib.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.03 - nodes in this community are weakly interconnected._
- **Should `src-tauri/src/app.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.04 - nodes in this community are weakly interconnected._
- **Should `src-tauri/src/nlu/input.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.04 - nodes in this community are weakly interconnected._