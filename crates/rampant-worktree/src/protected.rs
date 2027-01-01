//! The paths a project's `.rampant.yaml` `protected:` key names: tests, CI
//! config and other checks an agent must not weaken. A change under one
//! flags the worktree (rampantd's signals), and Claude's edits of one are
//! refused before they happen.
//!
//! A worktree's protection is what its own config and its project's main
//! checkout's config declare together, so an agent can't lift it by
//! editing the worktree's copy: with any pattern declared, those config
//! files are protected too.

use std::path::{Path, PathBuf};

use crate::config::{Selected, current};

/// One pattern, relative to the checkout's root.
#[derive(Clone, Debug)]
struct Rule {
    /// The directory of the config that declared it, relative to the root.
    dir: PathBuf,
    text: String,
    glob: glob::Pattern,
}

/// The protected paths of one checkout.
#[derive(Clone, Debug, Default)]
pub struct Protected {
    rules: Vec<Rule>,
    /// The config files that declare them, relative to the root.
    files: Vec<PathBuf>,
}

impl Protected {
    /// The patterns `selected` declare, each relative to its directory.
    pub fn of<'a>(selected: impl IntoIterator<Item = &'a Selected> + Clone) -> Self {
        let mut out = Self::default();
        for s in selected.clone() {
            for text in &s.project.protected {
                let trimmed = text.trim_end_matches('/');
                let Ok(glob) = glob::Pattern::new(trimmed) else {
                    continue;
                };
                out.rules.push(Rule {
                    dir: s.relative.clone(),
                    text: text.clone(),
                    glob,
                });
            }
        }
        if !out.rules.is_empty() {
            for s in selected {
                let file = s.relative.join(crate::config::PROJECT_FILE);
                if !out.files.contains(&file) {
                    out.files.push(file);
                }
            }
        }
        out
    }

    /// `checkout`'s protection: its own config's and that of `main`, the
    /// project's main checkout.
    pub fn lookup(
        checkout: &Path,
        main: &Path,
        defaults: &rampant_config::worktree::Defaults,
    ) -> Result<Self, String> {
        let own = current(checkout, checkout, main, defaults)?;
        let mut all = vec![own];
        if main != checkout {
            all.push(current(main, main, main, defaults)?);
        }
        Ok(Self::of(&all))
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The pattern that protects `path`, relative to the checkout's root,
    /// if one does: it matches the path or a directory holding it.
    pub fn matching(&self, path: &Path) -> Option<&str> {
        if self.files.iter().any(|f| f == path) {
            return Some(crate::config::PROJECT_FILE);
        }
        let options = glob::MatchOptions {
            require_literal_separator: true,
            ..Default::default()
        };
        self.rules.iter().find_map(|rule| {
            let rel = path.strip_prefix(&rule.dir).ok()?;
            rel.ancestors()
                .filter(|a| !a.as_os_str().is_empty())
                .any(|a| rule.glob.matches_path_with(a, options))
                .then_some(rule.text.as_str())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(relative: &str, patterns: &[&str]) -> Selected {
        let text = format!(
            "protected: [{}]",
            patterns
                .iter()
                .map(|p| format!("{p:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        Selected {
            file: None,
            dir: PathBuf::from("/r").join(relative),
            relative: relative.into(),
            project: rampant_config::worktree::parse_project(&text, &Default::default()).unwrap(),
        }
    }

    #[test]
    fn a_pattern_protects_what_it_matches_and_what_is_under_it() {
        let p = Protected::of(&[selected("", &["tests/", "*.lock", "ci/**/*.yml"])]);
        assert_eq!(p.matching(Path::new("tests/a/b.rs")), Some("tests/"));
        assert_eq!(p.matching(Path::new("Cargo.lock")), Some("*.lock"));
        assert_eq!(p.matching(Path::new("sub/Cargo.lock")), None);
        assert_eq!(p.matching(Path::new("ci/x/y.yml")), Some("ci/**/*.yml"));
        assert_eq!(p.matching(Path::new("src/tests.rs")), None);
        assert_eq!(
            p.matching(Path::new(".rampant.yaml")),
            Some(".rampant.yaml")
        );
    }

    #[test]
    fn a_nested_config_protects_under_its_directory() {
        let p = Protected::of(&[selected("app", &["tests"])]);
        assert!(p.matching(Path::new("app/tests/x.py")).is_some());
        assert!(p.matching(Path::new("tests/x.py")).is_none());
    }

    #[test]
    fn nothing_is_protected_without_patterns() {
        let p = Protected::of(&[selected("", &[])]);
        assert!(p.is_empty());
        assert_eq!(p.matching(Path::new(".rampant.yaml")), None);
    }
}
