//! Whose History is whose: the directories each profile's Claude and Pi
//! sessions are listed from, and the profile of each indexed session.
//!
//! With profiles, only their directories are listed, a session being the
//! profile's whose directory lists its transcript, the first profile's of
//! a directory two name. Without profiles, every session is the implicit
//! profile's.

use std::path::PathBuf;

use rampant_config::Config;
use rampant_history::index::Owned;
use rampant_history::{Harness, Store};

use crate::profile::canonical;

/// What [`Owners::owner`] reads, taken once a sync.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Owners {
    /// The directories sessions are listed from, with their profiles.
    pub(crate) stores: Vec<Store>,
}

impl Owners {
    /// The owners `config` gives; sessions under each directory `claude`
    /// runs reported too without profiles.
    pub(crate) fn of(config: &Config, claude: Vec<PathBuf>) -> Self {
        let Some(profiles) = &config.profiles else {
            let implicit = rampant_config::IMPLICIT_PROFILE;
            let mut stores: Vec<Store> = (claude.into_iter())
                .map(|root| Store::new(Harness::Claude, root, implicit))
                .collect();
            stores.extend(
                rampant_history::adapters::env_stores()
                    .into_iter()
                    .filter(|s| s.harness != Harness::Claude),
            );
            return Self { stores };
        };
        let mut stores = Vec::new();
        for p in profiles {
            for (harness, dir) in [(Harness::Claude, &p.claude_dir), (Harness::Pi, &p.pi_dir)] {
                stores.push(Store::new(harness, canonical(dir), &p.id));
            }
        }
        Self { stores }
    }

    /// The profile whose session `session` is, if any is.
    pub(crate) fn owner(&self, session: &Owned<'_>) -> Option<String> {
        rampant_history::adapters::owner(&self.stores, session.harness, session.path)
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::tests::profile;

    /// Each profile's transcripts are its own, wherever its directories
    /// are, the first profile's of a directory two name.
    #[test]
    fn each_session_is_the_profile_s_that_keeps_it() {
        let tmp = tempfile::tempdir().unwrap();
        let base = rampant_core::os::canonicalize(tmp.path()).unwrap();
        let mut work = profile("work", &base, true);
        work.roots = vec![base.join("work")];
        let mut personal = profile("personal", &base, true);
        personal.roots = vec![base.join("code")];
        personal.default = true;
        personal.pi_dir = work.pi_dir.clone();
        let config = Config {
            profiles: Some(vec![work, personal]),
            ..Config::default()
        };
        let owners = Owners::of(&config, Vec::new());
        let owner = |owners: &Owners, harness, native_id, path: PathBuf, cwd: &str| {
            owners.owner(&Owned {
                harness,
                native_id,
                path: &path,
                cwd,
            })
        };
        let claude = |id: &str| base.join(format!(".claude-{id}/projects/-x/s.jsonl"));
        assert_eq!(
            owner(&owners, Harness::Claude, "c", claude("work"), "/elsewhere").as_deref(),
            Some("work")
        );
        assert_eq!(
            owner(&owners, Harness::Claude, "c", claude("personal"), "").as_deref(),
            Some("personal")
        );
        assert_eq!(
            owner(
                &owners,
                Harness::Claude,
                "c",
                base.join(".claude/projects/x.jsonl"),
                ""
            ),
            None
        );
        // A Pi directory two profiles name is the first's.
        let pi = base.join(".pi-work/agent/sessions/--w--/s.jsonl");
        assert_eq!(
            owner(&owners, Harness::Pi, "x", pi, "").as_deref(),
            Some("work")
        );

        // Without profiles, every session is the implicit profile's.
        let implicit = Owners::of(&Config::default(), vec![base.join("claude")]);
        assert_eq!(
            owner(
                &implicit,
                Harness::Claude,
                "c",
                base.join("claude/projects/-x/s.jsonl"),
                ""
            )
            .as_deref(),
            Some(rampant_config::IMPLICIT_PROFILE)
        );
    }
}
