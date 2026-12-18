# Contributing to MISO

Use Node.js 22.12 or newer and install dependencies with `npm ci`.

Edit application code in `src`, artwork in `src/assets`, and tests in `tests`. Generated `dist`, `release`, and `artifacts` folders are not committed. See [the artwork guide](src/assets/README.md) for replacement names and supported formats.

Before opening a pull request, run:

```sh
npm run format:check
npm run check
```

For renderer, OAuth, storage, or IPC changes, also run `npm run smoke` in a desktop session. For Windows packaging changes, run `npm run dist`, `npm run smoke:packaged`, and `npm run test:installer` on Windows. The installer tests compile isolated NSIS fixtures for upgrade scope, failed removal, same/different-directory replacement, and profile preservation; they never use the production install registration.

Tests must use synthetic accounts and mocked providers, not personal calendar data or live credentials. Never attach unredacted logs, screenshots, tokens, OAuth credential files, or OS user-data folders. Live Google acceptance checks belong in a dedicated test account.

Explain the problem, resulting behavior, and checks performed in the pull request. Report security issues privately; see [SECURITY.md](SECURITY.md).

## Rust/Tauri development

MISO 1.0.13 uses the Rust backend in `src-tauri` and shares `src/renderer` with the Electron compatibility build. On Windows, install the MSVC build tools, WebView2, and Rust 1.94 through rustup. Quit an installed instance before launching a development session with the same app identity.

```powershell
rustup toolchain install 1.94.0 --profile minimal
npm ci
npm start
```

For backend changes, build the renderer with `npm run build`, then run `cargo +1.94.0 test --manifest-path src-tauri/Cargo.toml --locked`. Use the [port checklist](docs/RUST-PORT.md#building-and-signing-the-windows-bridge) for the Windows packaging steps and synthetic profile tests. For changes to window rendering or placement, run the [Windows manual checklist](docs/MANUAL_TESTS.md#rusttauri-1013-on-windows) as well. `npm run start:electron` and `npm run dist` exercise the Electron compatibility build.
