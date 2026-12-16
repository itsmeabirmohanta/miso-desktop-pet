//! Which directories the app reads and writes.
//!
//! The Electron profile is only ever a migration *source* and is never
//! written, so users can roll back to the Electron build. Its location is
//! chosen exactly like `profilePath` in src/main/index.ts:
//! `--user-data-dir`, then recovery (`--recovery-profile` or the
//! `miso-recovery-selected` marker), then `butler-desktop`.
//!
//! The Rust store lives in its own directory: `--data-dir=<dir>` when given,
//! `<user-data-dir>.rust` for an isolated `--user-data-dir` run, otherwise
//! `%APPDATA%\dev.butler.desktop` (with a `dev` subfolder in debug builds so
//! development never touches release data).

use std::path::{Path, PathBuf};

pub const RECOVERY_MARKER: &str = "miso-recovery-selected";
/// Debug builds read a real Electron profile only when this is set to "1".
pub const ALLOW_REAL_PROFILE_ENV: &str = "MISO_ALLOW_REAL_PROFILE";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacySource {
    /// `--user-data-dir`: an explicit (often isolated/synthetic) profile.
    Explicit,
    /// `miso-recovery`, selected by flag or marker.
    Recovery,
    /// The standard `butler-desktop` profile.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Electron profile to migrate from, if one may be read.
    pub legacy: Option<PathBuf>,
    pub legacy_source: LegacySource,
    /// Directory owned by the Rust build.
    pub data: PathBuf,
}

/// Value of a Chromium-style `--name=value` (or `--name value`) switch.
pub fn switch_value(args: &[String], name: &str) -> Option<String> {
    let flag = format!("--{name}");
    let prefix = format!("{flag}=");
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value.to_string()).filter(|v| !v.is_empty());
        }
        if *arg == flag {
            return iter.next().cloned().filter(|v| !v.starts_with("--"));
        }
    }
    None
}

pub fn resolve(app_data: &Path, args: &[String], debug: bool, allow_real: bool) -> Paths {
    let explicit = switch_value(args, "user-data-dir").map(PathBuf::from);
    let explicit_dir = explicit.clone();
    let recovery =
        args.iter().any(|a| a == "--recovery-profile") || app_data.join(RECOVERY_MARKER).exists();
    let (legacy, legacy_source) = match explicit {
        Some(dir) => (Some(dir), LegacySource::Explicit),
        None if recovery => (Some(app_data.join("miso-recovery")), LegacySource::Recovery),
        None => (Some(app_data.join("butler-desktop")), LegacySource::Default),
    };
    // Development must not read real user data unless explicitly allowed.
    let legacy = if debug && legacy_source != LegacySource::Explicit && !allow_real {
        None
    } else {
        legacy
    };
    let data = match (switch_value(args, "data-dir"), &explicit_dir) {
        (Some(dir), _) => PathBuf::from(dir),
        // An explicit Electron profile means an isolated run: keep the Rust
        // data beside it so the real data directory is never created by a
        // test (a stray vault there would block the real migration).
        (None, Some(dir)) => {
            let mut name = dir.as_os_str().to_owned();
            name.push(".rust");
            PathBuf::from(name)
        }
        (None, None) => {
            let base = app_data.join("dev.butler.desktop");
            if debug { base.join("dev") } else { base }
        }
    };
    Paths {
        legacy,
        legacy_source,
        data,
    }
}

/// Resolve for the running process.
pub fn current(app_data: &Path) -> Paths {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let allow = std::env::var(ALLOW_REAL_PROFILE_ENV).as_deref() == Ok("1");
    resolve(app_data, &args, cfg!(debug_assertions), allow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("miso-profile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn switches_accept_equals_and_space_forms() {
        assert_eq!(
            switch_value(&args(&["--user-data-dir=C:/x"]), "user-data-dir").as_deref(),
            Some("C:/x")
        );
        assert_eq!(
            switch_value(&args(&["--user-data-dir", "C:/y"]), "user-data-dir").as_deref(),
            Some("C:/y")
        );
        assert_eq!(
            switch_value(&args(&["--user-data-dir", "--safe-mode"]), "user-data-dir"),
            None
        );
        assert_eq!(
            switch_value(&args(&["--user-data-dir="]), "user-data-dir"),
            None
        );
        assert_eq!(switch_value(&args(&["--other=1"]), "user-data-dir"), None);
    }

    #[test]
    fn release_follows_electron_order() {
        let app_data = temp("order");
        let p = resolve(&app_data, &[], false, false);
        assert_eq!(p.legacy, Some(app_data.join("butler-desktop")));
        assert_eq!(p.data, app_data.join("dev.butler.desktop"));

        let p = resolve(&app_data, &args(&["--recovery-profile"]), false, false);
        assert_eq!(p.legacy_source, LegacySource::Recovery);
        assert_eq!(p.legacy, Some(app_data.join("miso-recovery")));

        std::fs::write(app_data.join(RECOVERY_MARKER), "1").unwrap();
        let p = resolve(&app_data, &[], false, false);
        assert_eq!(p.legacy, Some(app_data.join("miso-recovery")));

        let p = resolve(
            &app_data,
            &args(&["--user-data-dir=D:/synthetic"]),
            false,
            false,
        );
        assert_eq!(p.legacy_source, LegacySource::Explicit);
        assert_eq!(p.legacy, Some(PathBuf::from("D:/synthetic")));
        assert_eq!(p.data, PathBuf::from("D:/synthetic.rust"));
        let _ = std::fs::remove_dir_all(app_data);
    }

    #[test]
    fn isolated_runs_never_write_the_default_data_dir() {
        let app_data = temp("isolated");
        for debug in [false, true] {
            let default = resolve(&app_data, &[], debug, false).data;
            let p = resolve(
                &app_data,
                &args(&["--user-data-dir", "D:/iso"]),
                debug,
                false,
            );
            assert_ne!(p.data, default);
            assert_ne!(
                p.data,
                PathBuf::from("D:/iso"),
                "never inside the Electron profile"
            );
        }
        let _ = std::fs::remove_dir_all(app_data);
    }

    #[test]
    fn debug_builds_never_read_real_profiles_by_default() {
        let app_data = temp("debug");
        let p = resolve(&app_data, &[], true, false);
        assert_eq!(p.legacy, None);
        assert_eq!(p.data, app_data.join("dev.butler.desktop").join("dev"));
        assert!(resolve(&app_data, &[], true, true).legacy.is_some());
        let p = resolve(
            &app_data,
            &args(&["--user-data-dir=D:/synthetic", "--data-dir=D:/rust"]),
            true,
            false,
        );
        assert_eq!(p.legacy, Some(PathBuf::from("D:/synthetic")));
        assert_eq!(p.data, PathBuf::from("D:/rust"));
        let _ = std::fs::remove_dir_all(app_data);
    }
}
