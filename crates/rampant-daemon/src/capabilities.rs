//! What a session holds, for the Rule of Two: never give one agent
//! untrusted input, secrets and the power to act outside all at once.
//!
//! Each capability is what the session's profile declares
//! (`profiles.<id>.capabilities`), else derived:
//!
//! - untrusted input: yes. Every session can browse with Rampant's browser
//!   and read GitHub issues and pull requests.
//! - secrets: whether the environment the agent starts with has a
//!   credential-like variable ([`crate::launch::is_secret`]), proxies aside.
//! - external actions: yes. An agent can push and run `gh` with its
//!   profile's logins.
//!
//! Only a profile with a `capabilities` block is checked (opt-in), so
//! profiles without one, the implicit one among them, see no notice.
//! `agents.rule_of_two` says what starting a session holding all three does:
//! a notice in its timeline, or no start. This is hygiene that lowers risk,
//! not a security boundary: an agent can still run any shell command with
//! the machine's credentials.

use std::collections::BTreeMap;

use rampant_config::{Capabilities as Declared, RuleOfTwo, Secrets};
use rusqlite::{Connection, params};

/// A session's capabilities, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    /// Whether the profile declares capabilities, opting in to the check.
    pub declared: bool,
    pub untrusted_input: bool,
    /// The variables that are secrets; empty for none. A profile that says
    /// `secrets: true` holds `["(declared)"]`.
    pub secrets: Vec<String>,
    pub external_actions: bool,
}

impl Held {
    /// `declared` over what `env`, the agent's environment, shows.
    pub fn derive(declared: &Declared, env: &BTreeMap<String, String>) -> Self {
        let secrets = match &declared.secrets {
            Some(Secrets::Flag(false)) => Vec::new(),
            Some(Secrets::Flag(true)) => vec!["(declared)".to_owned()],
            Some(Secrets::Named(names)) => names.clone(),
            None => env
                .iter()
                .filter(|(k, v)| {
                    !v.is_empty()
                        && crate::launch::is_secret(k)
                        && !k.to_ascii_uppercase().contains("PROXY")
                })
                .map(|(k, _)| k.clone())
                .collect(),
        };
        Self {
            declared: declared.declared,
            untrusted_input: declared.untrusted_input.unwrap_or(true),
            secrets,
            external_actions: declared.external_actions.unwrap_or(true),
        }
    }

    /// Whether it holds all three.
    pub fn all_three(&self) -> bool {
        self.untrusted_input && !self.secrets.is_empty() && self.external_actions
    }

    /// One line for the session info, e.g. `untrusted input, secrets
    /// (GH_TOKEN), external actions`. Names only, never values.
    pub fn summary(&self) -> String {
        let mut held = Vec::new();
        if self.untrusted_input {
            held.push("untrusted input".to_owned());
        }
        if !self.secrets.is_empty() {
            held.push(format!("secrets ({})", self.secrets.join(", ")));
        }
        if self.external_actions {
            held.push("external actions".to_owned());
        }
        match held.is_empty() {
            true => "none".to_owned(),
            false => held.join(", "),
        }
    }
}

/// What starting a session holding `held` does under `rule`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Start,
    /// Start, with this notice.
    Warn(String),
    /// Don't; this says why.
    Refuse(String),
}

pub(crate) fn check(rule: RuleOfTwo, profile: &str, held: &Held) -> Verdict {
    if rule == RuleOfTwo::Off || !held.declared || !held.all_three() {
        return Verdict::Start;
    }
    let what = format!(
        "Rule of Two: profile {profile} gives this session untrusted input, secrets ({}) and \
         external actions at once",
        held.secrets.join(", ")
    );
    let fix = "set one of them to false under profiles.<id>.capabilities";
    match rule {
        RuleOfTwo::Refuse => Verdict::Refuse(format!(
            "{what}; agents.rule_of_two is refuse, so it doesn't start ({fix})"
        )),
        _ => Verdict::Warn(format!("{what}. Consider dropping one ({fix}).")),
    }
}

/// Adds `text` to `session`'s timeline notices unless the latest one says
/// it already; whether it added it.
pub(crate) fn notice(db: &Connection, session: &str, text: &str) -> rusqlite::Result<bool> {
    let last: Option<String> = db
        .query_row(
            "SELECT text FROM ci_notices WHERE session = ?1 AND text LIKE 'Rule of Two:%' \
             ORDER BY at_ms DESC, rowid DESC LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .ok();
    if last.as_deref() == Some(text) {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO ci_notices VALUES (?1, ?2, ?3)",
        params![session, rampant_core::clock::system_ms(), text],
    )?;
    Ok(true)
}

/// Refuses an external action rampantd would run for a profile that
/// declares `external_actions: false`.
pub(crate) fn allow_external(declared: &Declared, profile: &str, what: &str) -> Result<(), String> {
    match declared.external_actions {
        Some(false) => Err(format!(
            "profile {profile} has external_actions: false, so rampant won't {what} for it"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn capabilities_are_declared_or_derived() {
        let e = env(&[
            ("GH_TOKEN", "x"),
            ("EMPTY_TOKEN", ""),
            ("HTTPS_PROXY", "http://u:p@h"),
            ("PATH", "/bin"),
        ]);
        let held = Held::derive(&Declared::default(), &e);
        assert_eq!(
            held,
            Held {
                declared: false,
                untrusted_input: true,
                secrets: vec!["GH_TOKEN".into()],
                external_actions: true,
            }
        );
        assert!(held.all_three());
        assert_eq!(
            held.summary(),
            "untrusted input, secrets (GH_TOKEN), external actions"
        );
        let none = Held::derive(&Declared::default(), &env(&[("PATH", "/bin")]));
        assert!(none.secrets.is_empty() && !none.all_three());
        let declared = Declared {
            declared: true,
            untrusted_input: Some(false),
            secrets: Some(Secrets::Flag(false)),
            external_actions: Some(false),
        };
        let held = Held::derive(&declared, &e);
        assert_eq!(held.summary(), "none");
        let named = Declared {
            secrets: Some(Secrets::Named(vec!["DB_URL".into()])),
            ..Declared::default()
        };
        assert_eq!(Held::derive(&named, &e).secrets, ["DB_URL"]);
        let flag = Declared {
            secrets: Some(Secrets::Flag(true)),
            ..Declared::default()
        };
        assert!(Held::derive(&flag, &env(&[])).all_three());
    }

    #[test]
    fn all_three_warn_or_refuse_as_configured() {
        let undeclared = Held::derive(&Declared::default(), &env(&[("API_KEY", "k")]));
        assert_eq!(
            check(RuleOfTwo::Refuse, "work", &undeclared),
            Verdict::Start
        );
        let opted = Declared {
            declared: true,
            ..Declared::default()
        };
        let all = Held::derive(&opted, &env(&[("API_KEY", "k")]));
        assert!(
            matches!(check(RuleOfTwo::Warn, "work", &all), Verdict::Warn(t) if t.starts_with("Rule of Two: profile work") && t.contains("API_KEY") && !t.contains("\"k\""))
        );
        assert!(
            matches!(check(RuleOfTwo::Refuse, "work", &all), Verdict::Refuse(t) if t.contains("doesn't start"))
        );
        assert_eq!(check(RuleOfTwo::Off, "work", &all), Verdict::Start);
        let two = Held {
            external_actions: false,
            ..all
        };
        assert_eq!(check(RuleOfTwo::Refuse, "work", &two), Verdict::Start);
    }

    #[test]
    fn a_notice_is_added_once_in_a_row() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ci_notices(session,at_ms,text);")
            .unwrap();
        assert!(notice(&db, "s", "Rule of Two: x").unwrap());
        assert!(!notice(&db, "s", "Rule of Two: x").unwrap());
        assert!(notice(&db, "t", "Rule of Two: x").unwrap());
    }

    #[test]
    fn external_actions_false_refuses() {
        let off = Declared {
            external_actions: Some(false),
            ..Declared::default()
        };
        let err = allow_external(&off, "work", "push").unwrap_err();
        assert!(err.contains("external_actions: false") && err.contains("push"));
        assert!(allow_external(&Declared::default(), "work", "push").is_ok());
    }
}
