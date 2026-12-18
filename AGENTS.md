# Working in MISO

## Understand the codebase first

Before answering architecture questions or changing code:

1. Read [graphify-out/README.md](graphify-out/README.md) for the architecture entry points, map coverage, and refresh guidance.
2. Read [graphify-out/GRAPH_REPORT.md](graphify-out/GRAPH_REPORT.md), especially the communities, central nodes, and connections relevant to the task.
3. Search [graphify-out/graph.json](graphify-out/graph.json) for the affected file or symbol and follow its imports, related symbols, and community neighbors. Use [graphify-out/graph.html](graphify-out/graph.html) when visual exploration helps. Inspect only the relevant portion of the JSON rather than dumping the entire graph into context.
4. Open the referenced source files and relevant tests before editing. The graph is a navigation aid: source code is authoritative. Check provenance and confidence; inferred calls or conceptual relationships require source verification. Historical verification documents do not establish that checks pass now.

If the map is missing or stale, inspect source directly and regenerate it with the `graphify` skill (`/graphify .`, or `/graphify . --update` for incremental extraction). Use `.graphifyignore` to keep dependencies, generated output, local artifacts, and artwork binaries out of the corpus. Refresh the map after changes to module boundaries, public contracts, imports, or documented architecture; check removed/renamed symbols for stale nodes. Do not block a small unrelated fix solely because Graphify is unavailable; report that the map needs refreshing.

## Architecture and boundaries

### Rust/Tauri release

MISO 1.0.13 is the current Windows release. `npm start` launches `src-tauri`, which shares the TypeScript renderer with Electron. Start at [the port checklist](docs/RUST-PORT.md) and [the codebase map](graphify-out/README.md).

- `src-tauri/src/lib.rs` initializes the app. `desktop.rs` and `pet.rs` manage windows and display placement. `bridge.js` implements the renderer side of `window.butler`, and `app.rs` handles Rust IPC against the shared contract.
- `src-tauri/src/profile.rs`, `store.rs`, `vault.rs`, and `dpapi.rs` handle profile selection, encrypted state, and Electron migration. Keep migration read-only against the legacy profile and verify it with a synthetic vault.
- The public 1.0.13 installer is unsigned and uses manual updates. `src-tauri/src/updates.rs` implements the signed Tauri path. `.github/workflows/release-tauri.yml` packages the Rust app. The future signed bridge and the installed legacy app have separate manifest requirements. See [shipping details](docs/SECURITY-AND-SHIPPING.md#rusttauri-1013-release).

### Electron compatibility build

- `npm run start:electron` launches the compatibility build. `src/main/index.ts` wires windows, IPC, accounts, synchronization, settings, and reminders.
- `src/main/preload.ts` exposes `window.butler`; `src/shared/types.ts` defines the `ButlerAPI` contract. Changes to IPC require checking all three layers: main handlers, preload, and renderer consumers.
- `src/main/calendar/` owns Google OAuth, providers, account routing, event mapping, and manual create/edit/delete flows. `src/main/sync/` owns feeds, concurrency, and reminder scheduling.
- `src/main/nlu/` parses optional AI commands; `src/main/controller.ts` executes the confirmation/clarification flow. Manual calendar features must continue working with AI disabled.
- AI discovery/configuration lives in `src/main/nlu/models.ts`, `configure.ts` and `errors.ts`; save a draft only after verification and keep secrets out of model-list responses. `assistantMode` selects AI-assisted or manual scheduling independently of `aiEnabled`. AI creation returns a saved event for manual review; existing-event changes still require confirmation.
- `src/main/settings/` owns encrypted local state and login startup. Keep credentials and account data in the main process; preserve sandboxing, context isolation, sender validation, and explicit edit/delete confirmation.
- `src/main/updates.ts` owns Electron in-app updates through `electron-updater` and GitHub Releases. They run in the main process with native dialogs and a tray item. Releases that support that channel must upload `MISO-Setup.exe`, its `.blockmap`, and `latest.yml` from the same build. `scripts/audit-release.mjs` checks the asset name and manifest. The manual legacy signing workflow is `.github/workflows/release.yml`.
- `src/renderer/` owns setup, dialogs, agenda, settings, and pet interactions; `src/shared/` holds contracts, branding, AI configuration, hotkeys, and placement helpers.
- `scripts/` handles build, assets, release audits, and smoke checks. Edit maintained source rather than generated `dist/`, `release/`, or `artifacts/` contents.

## Verification

Follow [CONTRIBUTING.md](CONTRIBUTING.md). Use Node.js 22.12 or newer and the scripts in `package.json`.

- For application changes, run `npm run format:check` and `npm run check` (typecheck, tests, build).
- For Rust changes, build the renderer first and run `cargo +1.94.0 test --manifest-path src-tauri/Cargo.toml --locked`.
- For renderer, OAuth, storage, or IPC changes, also run `npm run smoke` in a desktop session and follow the [Rust verification guidance](CONTRIBUTING.md#rusttauri-development) for the Tauri path.
- For Windows packaging changes, run `npm run dist`, `npm run smoke:packaged`, and `npm run test:installer` on Windows. For the Rust package, follow [the Windows bridge instructions](docs/RUST-PORT.md#building-and-signing-the-windows-bridge) and verify packaged startup. Preserve the stable installer GUID and user profile data. Upgrade tests must use isolated registrations and files.
- For documentation/map-only changes, validate links, graph provenance, edge endpoints, and generated output consistency; application checks are unnecessary unless application code also changes.

Use synthetic accounts and mocked providers in automated checks. Consult `docs/MANUAL_TESTS.md` for flows requiring live acceptance. Never put live credentials, personal calendar data, user profiles, or unredacted local artifacts in the graph or commits.
