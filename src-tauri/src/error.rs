//! Error model and user-facing messages (`errorMessage`, `calendarErrorMessage`,
//! `GoogleSignInError` from the Electron build). Remote text, URLs, headers
//! and tokens are never shown to the user.

use std::fmt;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoogleError {
    /// HTTP status, when Google answered.
    pub status: Option<u16>,
    /// `error.errors[].reason` values.
    pub reasons: Vec<String>,
    /// `error.status` (e.g. SERVICE_DISABLED).
    pub remote_status: Option<String>,
    /// OAuth-style `error` string (e.g. invalid_grant).
    pub error_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// A message written by MISO itself; safe to show.
    Message(String),
    /// `AIServiceError` with its code; `AI_ACCESS` is `AICredentialError`.
    Ai { code: &'static str, message: String },
    /// Google Calendar/OAuth API failure.
    Google(GoogleError),
    /// `GoogleSignInError`.
    SignIn {
        reason: &'static str,
        stage: &'static str,
    },
    /// Transport failure (DNS, TLS, timeout) with no remote answer.
    Network,
}

pub type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub fn msg(text: impl Into<String>) -> Self {
        Failure::Message(text.into())
    }
    pub fn ai(code: &'static str, message: impl Into<String>) -> Self {
        Failure::Ai {
            code,
            message: message.into(),
        }
    }
    pub fn credential(message: impl Into<String>) -> Self {
        Failure::ai("AI_ACCESS", message)
    }
    pub fn is_credential(&self) -> bool {
        matches!(
            self,
            Failure::Ai {
                code: "AI_ACCESS",
                ..
            }
        )
    }
    pub fn ai_code(&self) -> Option<&'static str> {
        match self {
            Failure::Ai { code, .. } => Some(code),
            _ => None,
        }
    }
    pub fn status(&self) -> Option<u16> {
        match self {
            Failure::Google(g) => g.status,
            _ => None,
        }
    }
    fn invalid_grant(&self) -> bool {
        matches!(self, Failure::Google(g) if g.error_code.as_deref() == Some("invalid_grant"))
    }

    /// `errorMessage()` in src/main/index.ts.
    pub fn user_message(&self) -> String {
        match self {
            Failure::Message(m) => m.chars().take(600).collect(),
            Failure::Ai { message, .. } => message.clone(),
            Failure::SignIn { reason, stage } => sign_in_message(reason, stage),
            Failure::Google(_) if self.status() == Some(412) => {
                "The event changed on Google. Please enter the command again.".into()
            }
            Failure::Google(_) if self.status() == Some(401) || self.invalid_grant() => {
                "Google access expired. Reconnect in Settings.".into()
            }
            Failure::Google(_) if self.status() == Some(403) => calendar_error_message(self),
            Failure::Google(_) if self.status() == Some(429) => {
                "Google is rate limited. Wait a moment and retry.".into()
            }
            _ => "The service could not complete this action. Nothing is queued. Check your calendar before retrying a write."
                .into(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for Failure {}

const RATE_REASONS: [&str; 3] = [
    "rateLimitExceeded",
    "userRateLimitExceeded",
    "quotaExceeded",
];

/// True for Google rate/quota reasons (`retryRead`, `calendarErrorMessage`).
pub fn rate_limited(g: &GoogleError) -> bool {
    g.reasons.iter().any(|r| RATE_REASONS.contains(&r.as_str()))
}

/// `calendarErrorMessage()` in src/main/calendar/provider.ts.
pub fn calendar_error_message(failure: &Failure) -> String {
    let empty = GoogleError::default();
    let g = match failure {
        Failure::Google(g) => g,
        _ => &empty,
    };
    let status = g.status;
    if g.reasons.iter().any(|r| r == "accessNotConfigured")
        || g.remote_status.as_deref() == Some("SERVICE_DISABLED")
    {
        return "Google Calendar API is disabled for this app’s Cloud project. Enable Calendar API, wait a few minutes, then retry sync.".into();
    }
    if status == Some(401) || g.error_code.as_deref() == Some("invalid_grant") {
        return "Google access expired or was revoked. Sign in again to restore access.".into();
    }
    if rate_limited(g) || status == Some(429) {
        return "Google quota or rate limit reached. Wait and retry sync.".into();
    }
    if status == Some(403) {
        return "Google denied calendar access. Sign in again and grant calendar permissions; check Workspace administrator restrictions.".into();
    }
    if status == Some(404) {
        return "A selected Google calendar no longer exists or is inaccessible. Check your calendar selection.".into();
    }
    "Could not reach Google Calendar. Check your connection and retry sync.".into()
}

/// Sign-in reasons from src/main/calendar/auth-errors.ts.
pub const SIGN_IN_REASONS: [&str; 15] = [
    "invalid_client",
    "unauthorized_client",
    "invalid_grant",
    "invalid_request",
    "redirect_uri_mismatch",
    "access_denied",
    "invalid_scope",
    "network",
    "certificate",
    "cancelled",
    "timeout",
    "missing_refresh_token",
    "missing_identity",
    "unknown",
    "state",
];

fn sign_in_text(reason: &str) -> &'static str {
    match reason {
        "invalid_client" => {
            "Google rejected MISO's OAuth client configuration. The publisher must check the Desktop client ID and matching client secret, then rebuild the installer."
        }
        "unauthorized_client" => {
            "Google does not allow this OAuth client to use desktop sign-in. The publisher must configure a Desktop app client."
        }
        "invalid_grant" => {
            "Google rejected the sign-in code. Try signing in again. Check that the device date and time are correct."
        }
        "invalid_request" => {
            "Google rejected the sign-in exchange. The publisher must check the Desktop OAuth configuration and callback settings."
        }
        "redirect_uri_mismatch" => {
            "Google rejected the callback address. MISO needs a Desktop OAuth client with a loopback callback."
        }
        "access_denied" => {
            "Google sign-in was denied. Check the app's permitted test users or Workspace administrator restrictions."
        }
        "invalid_scope" => {
            "Google rejected the requested permissions. The publisher must check the app's Calendar scopes."
        }
        "network" => {
            "Could not reach Google's sign-in service. Check the internet connection, firewall or proxy, then retry."
        }
        "certificate" => {
            "The secure connection to Google could not be verified. Check the device clock and any proxy or antivirus HTTPS inspection settings."
        }
        "cancelled" => "Google sign-in was cancelled. No account was added.",
        "timeout" => "Google sign-in timed out. Try connecting again.",
        "missing_refresh_token" => {
            "Google did not issue offline access. Remove MISO's permission in your Google account and reconnect."
        }
        "missing_identity" => {
            "Google did not return a verified account identity. Try signing in again."
        }
        _ => {
            "Google sign-in could not finish. Retry once; if it fails again, share the stage and support code below with the publisher."
        }
    }
}

pub fn sign_in_message(reason: &str, stage: &str) -> String {
    format!(
        "{}\nStage: {stage}. Support code: GOOGLE_{}.",
        sign_in_text(reason),
        reason.to_uppercase()
    )
}

/// `signInError()`: classify a failure during a sign-in stage.
pub fn sign_in_error(failure: Failure, stage: &'static str) -> Failure {
    match failure {
        Failure::SignIn { .. } => failure,
        Failure::Google(ref g) => {
            let reason = g
                .error_code
                .as_deref()
                .and_then(|code| {
                    SIGN_IN_REASONS.iter().find(|r| {
                        **r == code && !["unknown", "network", "certificate", "state"].contains(r)
                    })
                })
                .copied()
                .unwrap_or("unknown");
            Failure::SignIn { reason, stage }
        }
        Failure::Network => Failure::SignIn {
            reason: "network",
            stage,
        },
        _ => Failure::SignIn {
            reason: "unknown",
            stage,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google(status: u16, reasons: &[&str]) -> Failure {
        Failure::Google(GoogleError {
            status: Some(status),
            reasons: reasons.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
    }

    // Ported from tests/calendar-errors.test.ts.
    #[test]
    fn calendar_errors_are_classified() {
        assert!(
            calendar_error_message(&google(403, &["accessNotConfigured"]))
                .contains("API is disabled")
        );
        let disabled = Failure::Google(GoogleError {
            status: Some(403),
            remote_status: Some("SERVICE_DISABLED".into()),
            ..Default::default()
        });
        assert!(calendar_error_message(&disabled).contains("API is disabled"));
        assert!(calendar_error_message(&google(401, &[])).contains("expired or was revoked"));
        assert!(
            calendar_error_message(&google(403, &["rateLimitExceeded"])).contains("rate limit")
        );
        assert!(calendar_error_message(&google(429, &[])).contains("rate limit"));
        assert!(
            calendar_error_message(&google(403, &["forbidden"])).contains("denied calendar access")
        );
        assert!(calendar_error_message(&google(404, &[])).contains("no longer exists"));
        assert!(calendar_error_message(&Failure::Network).contains("Could not reach"));
    }

    // Ported from tests/auth-errors.test.ts.
    #[test]
    fn sign_in_errors_name_stage_and_code() {
        let e = sign_in_error(
            Failure::Google(GoogleError {
                status: Some(400),
                error_code: Some("invalid_client".into()),
                ..Default::default()
            }),
            "token exchange",
        );
        let text = e.user_message();
        assert!(text.contains("OAuth client configuration"));
        assert!(text.contains("Stage: token exchange. Support code: GOOGLE_INVALID_CLIENT."));
        assert!(
            sign_in_error(Failure::Network, "browser sign-in")
                .user_message()
                .contains("GOOGLE_NETWORK")
        );
        let unknown = Failure::Google(GoogleError {
            error_code: Some("network".into()),
            ..Default::default()
        });
        assert!(
            sign_in_error(unknown, "token exchange")
                .user_message()
                .contains("GOOGLE_UNKNOWN")
        );
    }

    #[test]
    fn user_messages_never_echo_remote_detail() {
        assert_eq!(
            google(412, &[]).user_message(),
            "The event changed on Google. Please enter the command again."
        );
        assert_eq!(
            google(401, &[]).user_message(),
            "Google access expired. Reconnect in Settings."
        );
        assert!(
            google(500, &[])
                .user_message()
                .starts_with("The service could not complete")
        );
        assert!(
            Failure::Network
                .user_message()
                .starts_with("The service could not complete")
        );
        let long = "x".repeat(700);
        assert_eq!(Failure::msg(long).user_message().len(), 600);
    }
}
