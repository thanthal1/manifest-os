//! What an install needs, and nothing more: a **disk** to build on and a
//! **manifest** that says what the system is.
//!
//! Everything the person chooses about the installed system (their account,
//! hostname, answers to the manifest's survey) is written *into* the staged
//! manifest as ordinary fields, and the `manifest` engine applies it. The
//! installer never configures the installed system itself. See the build
//! philosophy in README.md: fix the engine, not the OS.

use serde::{Deserialize, Serialize};

/// One install, as every front-end hands it to the installer: written as JSON
/// and passed to `manifest-os provision --plan plan.json` (see the contract in
/// docs/front-ends.md). Unknown fields are an error, so a front-end's typo
/// fails loudly instead of being ignored.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallPlan {
    /// The whole disk to erase, e.g. `/dev/sda`.
    pub disk: String,
    /// The manifest to apply: a local path, an http(s) URL, or the name of one
    /// bundled on the ISO (`/usr/share/manifest-os/examples/<name>.json`).
    pub manifest: String,
    /// The person's account, merged into the manifest's `users` as its first
    /// (primary) user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    /// Overrides the manifest's `system.hostname`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Answers to the manifest's survey questions, by question id. Values keep
    /// their JSON type (`true`, `8080`, `["a", "b"]`), as the engine's checks
    /// for `boolean`, `number` and `multiselect` questions expect.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub answers: serde_json::Map<String, serde_json::Value>,
}

/// The primary account. Lands in the manifest as
/// `{ "name", "password", "groups": ["wheel"], "sudo": true }`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub username: String,
    pub password: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_keeps_answer_types_and_round_trips() {
        let raw = r#"{"disk":"/dev/vda","manifest":"sway-pro",
            "account":{"username":"ada","password":"pw"},
            "answers":{"tz":"Europe/Dublin","autologin":true,"port":8080}}"#;
        let plan: InstallPlan = serde_json::from_str(raw).unwrap();
        assert_eq!(plan.answers["autologin"], serde_json::Value::Bool(true));
        assert_eq!(plan.answers["port"], serde_json::json!(8080));
        let again: InstallPlan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(again.answers, plan.answers);
        assert_eq!(again.account.unwrap().username, "ada");
    }

    #[test]
    fn a_misspelt_field_is_an_error() {
        let err = serde_json::from_str::<InstallPlan>(r#"{"disk":"/dev/vda","manifest":"x","hostnmae":"box"}"#);
        assert!(err.unwrap_err().to_string().contains("hostnmae"));
    }
}
