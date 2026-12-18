# Security reporting

Do not disclose exploitable vulnerabilities, credentials, tokens, or personal calendar data in public issues or pull requests.

Use GitHub's private vulnerability reporting for this repository if the maintainer has enabled it. Otherwise, contact the maintainer through their GitHub profile to arrange a private reporting channel. Include affected versions, reproduction steps using synthetic data, and the expected impact. Do not send live credentials.

For protection boundaries and shipping requirements, read [security and shipping details](docs/SECURITY-AND-SHIPPING.md).

## Reporting issues in Rust/Tauri 1.0.13

Include the installer version, Windows version, and the affected component, such as the profile migration, renderer, or installer. The current Rust release uses a user-scoped Windows vault and a manual installer. Use a synthetic profile to reproduce migration or storage issues. See the [Rust/Tauri protection and update details](docs/SECURITY-AND-SHIPPING.md#rusttauri-1013-release).

The latest source and published release are the maintained versions; see [GitHub Releases](https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/latest). No security certification, response-time commitment, or guarantee against malware running as the logged-in OS user is implied. The [publication review](docs/PUBLICATION-REVIEW.md) describes what becomes visible when the repository is public.
