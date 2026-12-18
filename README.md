<div align="center">
  <h1>MISO : Your Little Butler</h1>
  <img src="src/assets/Miso-github-banner.jpg" alt="MISO — Your Little Butler, a desktop pet reminder companion" width="960">
  <p><strong>A little company on your desktop. A little help remembering what matters.</strong></p>
  <p>
    <a href="https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest"><img src="https://img.shields.io/badge/release-v1.0.13-FFC857?style=flat-square&amp;labelColor=1E1E2E" alt="MISO 1.0.13 stable Windows release"></a>
    <a href="https://github.com/itsmeabirmohanta/miso-desktop-pet/actions/workflows/check.yml"><img src="https://github.com/itsmeabirmohanta/miso-desktop-pet/actions/workflows/check.yml/badge.svg" alt="Build and verification status"></a>
    <img src="https://img.shields.io/badge/platform-Windows_x64-7ED389?style=flat-square&amp;labelColor=1E1E2E" alt="Windows x64">
    <img src="https://img.shields.io/badge/desktop_core-Rust_%2B_Tauri_2-E07A5F?style=flat-square&amp;labelColor=1E1E2E" alt="Rust and Tauri 2 desktop core">
    <img src="https://img.shields.io/badge/AI-optional-FFC857?style=flat-square&amp;labelColor=1E1E2E" alt="AI is optional">
  </p>
  <p>
    <a href="https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest/download/MISO-Setup.exe"><strong>Download for Windows (Rust/Tauri)</strong></a>
    &nbsp; · &nbsp;
    <a href="https://miso.abirmahanta.in/">Official website</a>
    &nbsp; · &nbsp;
    <a href="https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest">Release notes</a>
    &nbsp; · &nbsp;
    <a href="docs/USER-GUIDE.md">User guide</a>
  </p>
</div>

---

MISO is a small, draggable desktop cat that helps you keep up with Google Calendar meetings, tasks, reminders, and important dates. Click your companion, answer a few short prompts, and get back to your day. Calendar features work with **AI switched off** and require no AI key.

## MISO 1.0.13 · Rust and Tauri

[MISO 1.0.13](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/tag/v1.0.13-preview.1) is the stable Rust/Tauri release for Windows x64. It uses Rust 1.94 and Tauri 2.13.1, can migrate your existing encrypted MISO profile, and corrects pet placement on monitors with different display scales. The installer is unsigned and updates are installed manually. See the [Rust and Tauri port checklist](docs/RUST-PORT.md) for build instructions and verification status.

- **Upgrading from Electron?** Follow [reinstalling and upgrading](docs/USER-GUIDE.md#reinstalling-and-upgrading) to keep your saved profile.
- **Building from source?** `npm start` launches Tauri. See the [Windows build and verification instructions](CONTRIBUTING.md#rusttauri-development).
- **Checking a known issue?** The [release notes](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest) describe the pet-window rendering issue. The versioned tag retains its original `preview.1` suffix so existing download links work.

Visit **[miso.abirmahanta.in](https://miso.abirmahanta.in/)** for the product overview, [privacy policy](https://miso.abirmahanta.in/privacy-policy), and [terms of service](https://miso.abirmahanta.in/terms-of-service). The same links are available from MISO's setup, settings, and tray menu and open in your browser.

## Meet your butler

| A little help                     | How MISO helps                                                                                        |
| --------------------------------- | ----------------------------------------------------------------------------------------------------- |
| **Remember the day**              | Add tasks, timed reminders, birthdays, and yearly important dates.                                    |
| **Bring your calendars together** | Connect multiple Google accounts and choose which calendars to watch.                                 |
| **Stay in the flow**              | Use compact, centered prompts instead of opening the full settings panel.                             |
| **See what's next**               | Browse a seven-day agenda, view event details, review edits or deletions, and open Google Calendar.   |
| **Make room for your cat**        | Drag MISO anywhere on your screen. Its name appears on hover; hovering returns it to rest.            |
| **Add AI when you want it**       | Enable natural-language commands with a supported provider, a compatible endpoint, or a local server. |

<table>
  <tr>
    <td align="center"><img src="src/assets/mascot/idle/mascot.png" width="112" alt="MISO resting"><br><strong>Resting</strong></td>
    <td align="center"><img src="src/assets/mascot/happy/mascot.png" width="112" alt="MISO happy"><br><strong>Happy</strong></td>
    <td align="center"><img src="src/assets/mascot/sleep/mascot.png" width="112" alt="MISO sleeping"><br><strong>Sleeping</strong></td>
    <td align="center"><img src="src/assets/mascot/wink/mascot.png" width="112" alt="MISO winking after a save"><br><strong>Aye aye, boss</strong></td>
  </tr>
</table>

While idle, MISO changes pose every 15 seconds. Rotation pauses during interactions and respects reduced-motion preferences. The interface uses warm cream, charcoal, and butter-yellow accents with locally bundled Baloo 2 and Inter fonts. See the [brand guide](docs/UI-BRANDING.md).

Optional AI setup accepts your provider key and can discover and verify a model automatically. You can also load the available text models or enter a custom model ID. With AI enabled, switch between **AI-assisted** natural-language scheduling and **User-assisted** manual steps in the pet popup or Settings. A clear AI create command saves to Google Calendar, then shows an editable result; ambiguous commands ask for clarification. See [AI setup and scheduling modes](docs/USER-GUIDE.md#ai-setup-and-scheduling-modes) for providers, key requirements and quota troubleshooting.

## Start in three steps

1. **Install:** download the [Rust/Tauri MISO-Setup.exe](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest/download/MISO-Setup.exe), run it, and leave the launch option checked on the finish page, or open **MISO** later from Start.
2. **Connect:** sign in to your own Google account in your browser. Add more accounts and select your calendars in Settings.
3. **Ask:** click the cat or press **Ctrl+Alt+B** to add a reminder, task, important date, or view your calendar. Change the shortcut in Settings.

| Control                             | Action                                                    |
| ----------------------------------- | --------------------------------------------------------- |
| Click MISO                          | Open the quick-help dialog.                               |
| Hold the left mouse button and drag | Move the cat.                                             |
| Hover                               | Show the name and return to the resting pose.             |
| Ctrl+Alt+B                          | Open quick help; the combination is configurable.         |
| Settings button or tray menu        | Manage accounts, calendars, preferences, and optional AI. |

**Distribution status:** Windows x64 is the verified installer target. The current installer is unsigned and may show a Windows reputation warning. The publisher-configured release includes default Google sign-in configuration; Google's consent warning remains until the OAuth project completes the required verification. Download availability and Google approval are separate. See the [installation and troubleshooting guide](docs/USER-GUIDE.md).

The [release checksum](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest/download/MISO-Setup.exe.sha256) verifies the installer download. Each user connects their own accounts after installing.

## Your data

- **Stored on your device:** accounts, calendar cache, preferences, refresh tokens, and AI keys use operating-system-backed local encryption.
- **AI is your choice:** it is off by default. When enabled, typed commands and clarification context go to the provider or local server you select.
- **No analytics or crash-upload service is configured.** Calendar synchronization communicates with Google. Installed copies check GitHub Releases for updates; that check sends no account, calendar, or AI data.
- **Separate installations, separate data:** the installer excludes personal profiles, calendar data, private keys, and test screenshots.
- **Google app configuration is public-client configuration:** the bundled Desktop OAuth client ID and client secret are hidden in the settings UI but remain extractable from the installer. They are separate from personal account tokens.

OS encryption does not protect an unlocked device from malware running as its user. Read the [security and shipping details](docs/SECURITY-AND-SHIPPING.md), [publication review](docs/PUBLICATION-REVIEW.md), or [report a security issue privately](SECURITY.md).

## Build and customize

<details>
<summary><strong>Run from source</strong></summary>

On Windows, use Node.js **22.12 or newer**, npm, rustup, the MSVC build tools, and WebView2. Quit any running MISO instance before starting a development session.

```sh
git clone https://github.com/itsmeabirmohanta/miso-desktop-pet.git
cd miso-desktop-pet
npm ci
rustup toolchain install 1.94.0 --profile minimal
npm start
```

`npm start` launches the Rust/Tauri development build with its own profile. Use `npm run start:electron` to run the Electron compatibility build.

Source builds need a Google **Desktop app** OAuth client with Calendar API enabled. Enter it under **Setup / credentials → Advanced developer configuration**, or set `BUTLER_GOOGLE_CLIENT_ID` and `BUTLER_GOOGLE_CLIENT_SECRET` in your shell. Scripts do not automatically load `.env` files. [.env.example](.env.example) contains empty variable examples.

Development configuration is not automatically embedded in a release. Connected accounts must be removed before changing OAuth clients; **Restore default** is available when a build includes publisher configuration.

</details>

<details>
<summary><strong>Verify and package</strong></summary>

```sh
npm run check             # TypeScript, offline tests, development build
npm run smoke             # Electron workflows with isolated synthetic accounts
npm run format:check
npm run dist              # Electron compatibility installer and release audits
npm run smoke:packaged    # Electron archive/fuse audit and fresh-profile startup
node scripts/verify-packaged.mjs --safe-mode
```

The [Rust/Tauri packaging instructions](docs/RUST-PORT.md#building-and-signing-the-windows-bridge) cover building the Windows installer. The Electron compatibility commands above generate `release/MISO-Setup.exe` with a checksum and the `latest.yml`/`.blockmap` update assets. See [Publishing a release with in-app updates](docs/SECURITY-AND-SHIPPING.md#publishing-a-release-with-in-app-updates) for signed releases.

For a configured publisher build, supply `BUTLER_PUBLIC_GOOGLE_CLIENT_ID` and `BUTLER_PUBLIC_GOOGLE_CLIENT_SECRET`. To explicitly reuse the Desktop app configuration saved in your local MISO profile, run `npm run dist:configured`. This exports only the app's OAuth client configuration into the build environment; account tokens, AI keys, and calendar data are excluded.

Use only Desktop OAuth configuration for bundled defaults. Never embed personal account tokens, AI keys, service-account private keys, or confidential server credentials. Publisher builds in CI require default Google configuration before their installers can be uploaded; pull-request artifacts are labeled test builds.

See [verification results](docs/VERIFICATION.md) and the [manual acceptance checklist](docs/MANUAL_TESTS.md).

</details>

<details>
<summary><strong>Use your own artwork</strong></summary>

Edit `src/assets`; generated files in `dist` are rebuilt automatically.

```text
src/assets/
  branding/        logo.svg / logo.png / logo.webp, icon.ico, icon.png, tray.png
  mascot/
    idle/          mascot.svg / mascot.png / mascot.webp / mascot.gif
    walk/
    sleep/
    alert/
    happy/
    thinking/
    wink/
```

Each pose uses the same `mascot` base name. Build-time priority is WebP, PNG, GIF, then SVG. Missing poses use the original cat as a fallback. Keep transparent canvases consistent; the build preserves supplied artwork and generates the asset manifest. See the [artwork guide](src/assets/README.md).

</details>

## Explore further

| For users                                                                              | For contributors                           |
| -------------------------------------------------------------------------------------- | ------------------------------------------ |
| [Installation and troubleshooting](docs/USER-GUIDE.md)                                 | [Contributing](CONTRIBUTING.md)            |
| [Stable release](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest) | [Artwork guide](src/assets/README.md)      |
| [Privacy and security](docs/SECURITY-AND-SHIPPING.md)                                  | [Optimization notes](docs/OPTIMIZATION.md) |
| [Security reporting](SECURITY.md)                                                      | [Brand styling](docs/UI-BRANDING.md)       |

MISO is released under the [MIT License](LICENSE). Bundled fonts retain their respective [Baloo 2](src/assets/fonts/Baloo2-OFL.txt) and [Inter](src/assets/fonts/Inter-OFL.txt) licenses.

## Code signing policy

> **Status:** MISO 1.0.13 is unsigned. The signed update workflow still requires publisher signing configuration and end-to-end verification.

The signing workflow uses [SignPath.io](https://about.signpath.io) and [SignPath Foundation](https://signpath.org).

- **Committers and reviewers:** [itsmeabirmohanta](https://github.com/itsmeabirmohanta)
- **Approvers:** [itsmeabirmohanta](https://github.com/itsmeabirmohanta)

The workflow submits only MISO binaries built from this repository. The [Tauri release workflow](.github/workflows/release-tauri.yml) runs on GitHub-hosted runners and requests manual signing approvals. The [Electron workflow](.github/workflows/release.yml) covers compatibility builds. See the [privacy policy](https://miso.abirmahanta.in/privacy-policy), [Your data](#your-data), and [update requirements](docs/SECURITY-AND-SHIPPING.md#rusttauri-1013-release).

## Help MISO reach more desktops

Save the repository with a star, watch releases for updates, or share the [Windows release](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest) with someone who would enjoy a desktop companion. Have a question or an idea? Join [Discussions](https://github.com/itsmeabirmohanta/miso-desktop-pet/discussions). Report reproducible bugs and request features through the [issue forms](https://github.com/itsmeabirmohanta/miso-desktop-pet/issues/new/choose).

See [shareable links and a short product introduction](docs/SHARING.md).
