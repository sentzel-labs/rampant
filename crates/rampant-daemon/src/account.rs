//! Who a harness is signed in as, read from the files the harness itself
//! keeps its login in, for the usage meters' tooltips. Only the email
//! address and plan name are taken; tokens are never kept or logged.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rampant_protocol::Account;
use serde_json::Value;

/// The file Claude keeps its account in for a child with `env`:
/// `.claude.json` in `$CLAUDE_CONFIG_DIR` where that is set, else in the
/// home directory.
pub fn claude_config_file(env: &BTreeMap<String, String>) -> PathBuf {
    let dir = (env.get(rampant_model::Harness::CLAUDE_CONFIG_ENV))
        .or_else(|| env.get("HOME"))
        .filter(|d| !d.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    dir.join(".claude.json")
}

/// The account in Claude's config file at `path`.
pub fn claude(path: &std::path::Path) -> Option<Account> {
    claude_of(&std::fs::read_to_string(path).ok()?)
}

/// The account Claude's config JSON `body` names: its `oauthAccount`'s
/// `emailAddress` and `planDisplayName`. A login by API key has none.
pub fn claude_of(body: &str) -> Option<Account> {
    let v: Value = serde_json::from_str(body).ok()?;
    let account = &v["oauthAccount"];
    Some(Account {
        email: non_empty(&account["emailAddress"])?,
        plan: non_empty(&account["planDisplayName"]),
    })
}

fn non_empty(v: &Value) -> Option<String> {
    (v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(email: &str, plan: Option<&str>) -> Option<Account> {
        Some(Account {
            email: email.into(),
            plan: plan.map(Into::into),
        })
    }

    #[test]
    fn claude_names_its_oauth_account_and_plan() {
        let body = json!({
            "numStartups": 3,
            "oauthAccount": {
                "accountUuid": "u",
                "emailAddress": "sam@example.com",
                "displayName": "Sam",
                "organizationName": "Sam's Organization",
                "planDisplayName": "Max",
            },
            "projects": {},
        });
        assert_eq!(
            claude_of(&body.to_string()),
            account("sam@example.com", Some("Max"))
        );
        let no_plan = json!({"oauthAccount": {"emailAddress": "sam@example.com"}});
        assert_eq!(
            claude_of(&no_plan.to_string()),
            account("sam@example.com", None)
        );
        // Signed in with an API key, or not at all.
        assert_eq!(claude_of(r#"{"primaryApiKey":"x"}"#), None);
        assert_eq!(claude_of(r#"{"oauthAccount":{"emailAddress":""}}"#), None);
        assert_eq!(claude_of("not json"), None);
    }

    #[test]
    fn claudes_config_file_follows_its_config_dir_variable() {
        let env = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        assert_eq!(
            claude_config_file(&env(&[("HOME", "/h")])),
            PathBuf::from("/h/.claude.json")
        );
        assert_eq!(
            claude_config_file(&env(&[
                ("HOME", "/h"),
                ("CLAUDE_CONFIG_DIR", "/h/.claude-work")
            ])),
            PathBuf::from("/h/.claude-work/.claude.json")
        );
    }
}
