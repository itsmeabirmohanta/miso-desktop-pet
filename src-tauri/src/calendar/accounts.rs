//! Port of src/main/calendar/accounts.ts: route `acct:` calendar IDs to
//! per-account providers and track each account's connection status.

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use super::google::{decode_component, encode_component};
use super::{
    CalendarInfo, CalendarProvider, Event, EventList, ListOptions, map_limited, with_fields,
};
use crate::error::{Failure, Result, calendar_error_message};
use crate::settings::GoogleAccount;

pub fn scoped_calendar(account_id: &str, calendar_id: &str) -> String {
    format!(
        "acct:{}:{}",
        encode_component(account_id),
        encode_component(calendar_id)
    )
}

pub fn unpack_calendar(id: &str) -> Result<(String, String)> {
    static SCOPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^acct:([^:]+):(.+)$").unwrap());
    let invalid = || Failure::msg("Choose a calendar belonging to a connected account.");
    let c = SCOPED.captures(id).ok_or_else(invalid)?;
    Ok((
        decode_component(&c[1]).ok_or_else(invalid)?,
        decode_component(&c[2]).ok_or_else(invalid)?,
    ))
}

/// The account part of a scoped ID, or `None` when the ID is not scoped.
pub fn account_of(id: &str) -> Option<String> {
    unpack_calendar(id).ok().map(|(a, _)| a)
}

#[derive(Clone)]
struct Entry {
    provider: Arc<dyn CalendarProvider>,
    email: String,
    status: String,
    connected: bool,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    #[serde(flatten)]
    pub account: GoogleAccount,
    pub status: String,
    pub connected: bool,
}

type DefaultAccount = Box<dyn Fn() -> String + Send + Sync>;

pub struct AccountRouter {
    entries: Mutex<Vec<(String, Entry)>>,
    default_account: DefaultAccount,
    generation: AtomicU64,
}

impl AccountRouter {
    pub fn new(default_account: DefaultAccount) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            default_account,
            generation: AtomicU64::new(0),
        }
    }

    pub fn add(&self, id: &str, email: &str, provider: Arc<dyn CalendarProvider>) {
        let entry = Entry {
            provider,
            email: email.into(),
            status: "Connecting…".into(),
            connected: false,
            generation: self.generation.fetch_add(1, Ordering::SeqCst),
        };
        let mut entries = self.entries.lock().unwrap();
        match entries.iter_mut().find(|(k, _)| k == id) {
            Some(slot) => slot.1 = entry,
            None => entries.push((id.into(), entry)),
        }
    }

    pub fn remove(&self, id: &str) {
        self.entries.lock().unwrap().retain(|(k, _)| k != id);
    }

    pub fn has(&self, id: &str) -> bool {
        self.entries.lock().unwrap().iter().any(|(k, _)| k == id)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.lock().unwrap().is_empty()
    }

    pub fn statuses(&self, accounts: &[GoogleAccount]) -> Vec<AccountStatus> {
        let entries = self.entries.lock().unwrap();
        accounts
            .iter()
            .map(|a| {
                let e = entries.iter().find(|(k, _)| *k == a.id).map(|(_, e)| e);
                AccountStatus {
                    account: a.clone(),
                    status: e
                        .map(|e| e.status.clone())
                        .unwrap_or_else(|| "Not connected".into()),
                    connected: e.is_some_and(|e| e.connected),
                }
            })
            .collect()
    }

    fn entry(&self, id: &str) -> Option<Entry> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, e)| e.clone())
    }

    fn set_status(&self, id: &str, generation: u64, result: std::result::Result<(), &Failure>) {
        let mut entries = self.entries.lock().unwrap();
        if let Some((_, e)) = entries
            .iter_mut()
            .find(|(k, e)| k == id && e.generation == generation)
        {
            e.connected = result.is_ok();
            e.status = match result {
                Ok(()) => "Connected".into(),
                Err(f) => calendar_error_message(f),
            };
        }
    }

    async fn call<T, F, Fut>(&self, id: &str, f: F) -> Result<T>
    where
        F: FnOnce(Arc<dyn CalendarProvider>, String, String) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let (account, raw) = unpack_calendar(id)?;
        let entry = self.entry(&account).ok_or_else(|| {
            Failure::msg("This account was removed. Reconnect it before changing its events.")
        })?;
        let result = f(entry.provider.clone(), raw, account.clone()).await;
        self.set_status(&account, entry.generation, result.as_ref().map(|_| ()));
        result
    }
}

fn wrap(event: &Value, account: &str) -> Value {
    let raw = event["calendarId"].as_str().unwrap_or_default();
    with_fields(
        event,
        &[("calendarId", json!(scoped_calendar(account, raw)))],
    )
}

#[async_trait]
impl CalendarProvider for AccountRouter {
    async fn list_calendars(&self) -> Result<Vec<CalendarInfo>> {
        let entries = self.entries.lock().unwrap().clone();
        let results = map_limited(entries, 2, |(id, entry), _| async move {
            match entry.provider.list_calendars().await {
                Ok(calendars) => {
                    if self.entry(&id).map(|e| e.generation) != Some(entry.generation) {
                        return Vec::new();
                    }
                    self.set_status(&id, entry.generation, Ok(()));
                    calendars
                        .into_iter()
                        .map(|c| CalendarInfo {
                            id: scoped_calendar(&id, &c.id),
                            account_id: Some(id.clone()),
                            account_email: Some(entry.email.clone()),
                            ..c
                        })
                        .collect()
                }
                Err(error) => {
                    self.set_status(&id, entry.generation, Err(&error));
                    Vec::new()
                }
            }
        })
        .await?;
        Ok(results.into_iter().flatten().collect())
    }

    async fn ensure_calendar(&self, category: &str, zone: &str) -> Result<String> {
        let id = (self.default_account)();
        let entry = self
            .entry(&id)
            .ok_or_else(|| Failure::msg("Choose a connected account first."))?;
        let raw = entry.provider.ensure_calendar(category, zone).await?;
        Ok(scoped_calendar(&id, &raw))
    }

    async fn list_events(&self, id: &str, options: ListOptions) -> Result<EventList> {
        self.call(id, |p, raw, a| async move {
            let result = p.list_events(&raw, options).await?;
            Ok(EventList {
                items: result.items.iter().map(|e| wrap(e, &a)).collect(),
                ..result
            })
        })
        .await
    }

    async fn get_event(&self, id: &str, event_id: &str) -> Result<Event> {
        self.call(id, |p, raw, a| async move {
            Ok(wrap(&p.get_event(&raw, event_id).await?, &a))
        })
        .await
    }

    async fn create_event(&self, id: &str, event: Value) -> Result<Event> {
        self.call(id, |p, raw, a| async move {
            Ok(wrap(&p.create_event(&raw, event).await?, &a))
        })
        .await
    }

    async fn update_event(
        &self,
        id: &str,
        event_id: &str,
        patch: Value,
        etag: Option<&str>,
    ) -> Result<Event> {
        self.call(id, |p, raw, a| async move {
            Ok(wrap(
                &p.update_event(&raw, event_id, patch, etag).await?,
                &a,
            ))
        })
        .await
    }

    async fn delete_event(&self, id: &str, event_id: &str, etag: Option<&str>) -> Result<()> {
        self.call(id, |p, raw, _| async move {
            p.delete_event(&raw, event_id, etag).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::mock::{Call, MockProvider};
    use crate::error::GoogleError;
    use crate::settings::PetCalendars;

    fn router(default: &'static str) -> (AccountRouter, Arc<MockProvider>, Arc<MockProvider>) {
        let (a, b) = (
            Arc::new(MockProvider::sample()),
            Arc::new(MockProvider::sample()),
        );
        let r = AccountRouter::new(Box::new(move || default.to_string()));
        r.add("a", "a@example.test", a.clone());
        r.add("b", "b@example.test", b.clone());
        (r, a, b)
    }

    // Ported from tests/accounts-manual.test.ts ("multiple Google accounts").
    #[tokio::test]
    async fn routes_colliding_calendar_ids_and_preserves_identity() {
        let (r, a, b) = router("b");
        let calendars = r.list_calendars().await.unwrap();
        let ids: Vec<_> = calendars.iter().map(|c| c.id.clone()).collect();
        assert_eq!(
            ids,
            vec![scoped_calendar("a", "tasks"), scoped_calendar("b", "tasks")]
        );
        r.delete_event(&calendars[1].id, "event", Some("v1"))
            .await
            .unwrap();
        assert_eq!(
            b.calls().last(),
            Some(&Call::Delete(
                "tasks".into(),
                "event".into(),
                Some("v1".into())
            ))
        );
        assert_eq!(a.count(|c| matches!(c, Call::Delete(..))), 0);
        let listed = r
            .list_events(&calendars[0].id, ListOptions::default())
            .await
            .unwrap();
        assert_eq!(listed.items[0]["calendarId"], json!(calendars[0].id));
        assert_eq!(
            r.ensure_calendar("task", "UTC").await.unwrap(),
            calendars[1].id
        );
    }

    #[tokio::test]
    async fn isolates_expired_access_and_removal() {
        let (r, a, b) = router("b");
        *a.calendars_error.lock().unwrap() = Some(Failure::Google(GoogleError {
            error_code: Some("invalid_grant".into()),
            ..Default::default()
        }));
        assert_eq!(r.list_calendars().await.unwrap().len(), 1);
        let accounts: Vec<GoogleAccount> = ["a", "b"]
            .iter()
            .map(|id| GoogleAccount {
                id: id.to_string(),
                email: id.to_string(),
                pet_calendars: PetCalendars::default(),
            })
            .collect();
        let statuses = r.statuses(&accounts);
        assert_eq!(
            statuses.iter().map(|s| s.connected).collect::<Vec<_>>(),
            vec![false, true]
        );
        assert!(statuses[0].status.contains("expired or was revoked"));
        r.remove("a");
        let err = r
            .delete_event(&scoped_calendar("a", "tasks"), "event", None)
            .await
            .unwrap_err();
        assert!(err.user_message().contains("removed"));
        r.delete_event(&scoped_calendar("b", "tasks"), "event", None)
            .await
            .unwrap();
        assert_eq!(b.count(|c| matches!(c, Call::Delete(..))), 1);
    }

    #[test]
    fn round_trips_punctuation_in_ids() {
        assert_eq!(
            unpack_calendar(&scoped_calendar("a:b", "name+space@example.test")).unwrap(),
            ("a:b".into(), "name+space@example.test".into())
        );
        assert!(unpack_calendar("unscoped").is_err());
    }

    #[test]
    fn statuses_serialize_flat() {
        let r = AccountRouter::new(Box::new(String::new));
        let account = GoogleAccount {
            id: "x".into(),
            email: "x@example.test".into(),
            pet_calendars: PetCalendars::default(),
        };
        let v = serde_json::to_value(r.statuses(&[account])).unwrap();
        assert_eq!(v[0]["id"], "x");
        assert_eq!(v[0]["status"], "Not connected");
        assert_eq!(v[0]["petCalendars"], json!({}));
    }
}
