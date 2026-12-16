//! Port of src/main/calendar/oauth-config.ts. The default Desktop OAuth
//! client is embedded at build time (build.rs) and never served to webviews.

use crate::store::{Store, StoreError};

const BUNDLED: &str = include_str!(concat!(env!("OUT_DIR"), "/oauth-client.json"));

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OAuthDefaults {
    pub client_id: String,
    pub client_secret: String,
}

fn bundled() -> OAuthDefaults {
    let v: serde_json::Value = serde_json::from_str(BUNDLED).unwrap_or_default();
    OAuthDefaults {
        client_id: v["clientId"].as_str().unwrap_or("").into(),
        client_secret: v["clientSecret"].as_str().unwrap_or("").into(),
    }
}

/// `defaultOAuthConfig`: development builds may override from the environment.
pub fn defaults() -> OAuthDefaults {
    let b = bundled();
    let env = |name: &str| {
        if cfg!(debug_assertions) {
            std::env::var(name).ok().filter(|v| !v.is_empty())
        } else {
            None
        }
    };
    OAuthDefaults {
        client_id: env("BUTLER_GOOGLE_CLIENT_ID").unwrap_or(b.client_id),
        client_secret: env("BUTLER_GOOGLE_CLIENT_SECRET").unwrap_or(b.client_secret),
    }
}

/// `loadOAuthConfig`: adopt the bundled client for a new profile and keep its
/// secret current, but never touch a user's custom client.
pub fn load(store: &mut Store, defaults: &OAuthDefaults) -> Result<(), StoreError> {
    let id = &defaults.client_id;
    if store.settings().google_client_id.is_empty() && id.ends_with(".apps.googleusercontent.com") {
        store.save(|s| s.google_client_id = id.clone())?;
    }
    let secret = Some(defaults.client_secret.as_str()).filter(|s| !s.is_empty());
    if !id.is_empty()
        && &store.settings().google_client_id == id
        && store.secret("googleClientSecret") != secret
    {
        store.set_secret("googleClientSecret", &defaults.client_secret)?;
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::profile::{LegacySource, Paths};

    fn store() -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("miso-oauth-{}", uuid::Uuid::new_v4()));
        let paths = Paths {
            legacy: None,
            legacy_source: LegacySource::Default,
            data: dir.clone(),
        };
        (Store::open(&paths).unwrap(), dir)
    }

    fn fixture() -> OAuthDefaults {
        OAuthDefaults {
            client_id: "123-desktop.apps.googleusercontent.com".into(),
            client_secret: "app-secret".into(),
        }
    }

    // Ported from tests/oauth-config.test.ts.
    #[test]
    fn loads_bundled_defaults_for_a_new_profile() {
        let (mut s, dir) = store();
        load(&mut s, &fixture()).unwrap();
        assert_eq!(s.settings().google_client_id, fixture().client_id);
        assert_eq!(s.secret("googleClientSecret"), Some("app-secret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refreshes_a_stale_secret_for_the_bundled_client() {
        let (mut s, dir) = store();
        s.save(|x| x.google_client_id = fixture().client_id)
            .unwrap();
        s.set_secret("googleClientSecret", "outdated-secret")
            .unwrap();
        load(&mut s, &fixture()).unwrap();
        assert_eq!(s.secret("googleClientSecret"), Some("app-secret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preserves_a_custom_client() {
        let (mut s, dir) = store();
        s.save(|x| x.google_client_id = "456-custom.apps.googleusercontent.com".into())
            .unwrap();
        s.set_secret("googleClientSecret", "custom-secret").unwrap();
        load(&mut s, &fixture()).unwrap();
        assert_eq!(
            s.settings().google_client_id,
            "456-custom.apps.googleusercontent.com"
        );
        assert_eq!(s.secret("googleClientSecret"), Some("custom-secret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn embedded_defaults_parse() {
        let b = bundled();
        assert!(b.client_id.is_empty() || b.client_id.ends_with(".apps.googleusercontent.com"));
    }
}
