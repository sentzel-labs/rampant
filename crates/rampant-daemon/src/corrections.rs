//! Corrections the user repeats to agents, as suggestions for rules
//! ([`FetchReq::RuleSuggestions`](rampant_protocol::FetchReq::RuleSuggestions)).
//!
//! A pass over the prompts each of a project's sessions was sent
//! (`prompt_history`), without a model:
//!
//! - a **correction** is a prompt after the session's first (so it
//!   answers an agent's turn), short, and with a cue such as "don't",
//!   "stop", "never", "instead" or "wrong";
//! - corrections are **normalized** to their content words (lowercase,
//!   punctuation, cue and stop words gone, a plural's or tense's ending
//!   cut) and **clustered** greedily: one joins the first cluster whose
//!   words it shares enough of (Jaccard similarity);
//! - a cluster said in at least [`MIN_SESSIONS`] sessions is a
//!   suggestion, the most repeated first.
//!
//! Answers are kept for a day per project, as the daily pass; `fresh`
//! runs it again now.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

use rampant_protocol::{FetchBody, FetchError, ProjectId, RuleSuggestion};
use rusqlite::Connection;

use crate::{Shared, now_ms};

/// Sessions a correction must recur in to be suggested.
pub const MIN_SESSIONS: usize = 3;
/// How alike two corrections' words must be to cluster.
const SIMILAR: f64 = 0.4;
/// Longer prompts are tasks, not corrections.
const MAX_CHARS: usize = 400;
/// Suggestions an answer lists at most.
const LISTED: usize = 20;
/// Other wordings a suggestion carries at most.
const EXAMPLES: usize = 3;
/// How long an answer is kept.
const KEPT_MS: i64 = 24 * 60 * 60 * 1000;

/// Words that mark a correction, matched whole after normalizing
/// apostrophes away (`don't` is `dont`).
const CUES: &[&str] = &[
    "dont",
    "don",
    "stop",
    "never",
    "instead",
    "wrong",
    "shouldnt",
    "mustnt",
    "didnt",
    "wasnt",
    "isnt",
    "not",
    "revert",
    "undo",
    "avoid",
    "incorrect",
];

const STOP: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "to", "of", "in", "on", "for", "with", "at", "by", "it",
    "its", "this", "that", "these", "those", "is", "are", "was", "were", "be", "been", "do",
    "does", "did", "you", "your", "we", "i", "me", "my", "please", "just", "so", "as", "if",
    "then", "there", "here", "no", "can", "use", "using", "used", "should", "must", "any", "all",
    "from", "into", "again", "anymore", "ever", "always", "what", "when", "how", "like", "have",
    "has", "had", "will", "would", "could", "also", "make", "sure", "ok", "okay", "thanks",
    "thank", "one", "up", "out", "about",
];

/// The words of `text`, lowercase, apostrophes dropped, split on
/// anything not alphanumeric.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether `text` reads as a correction of an agent.
pub fn is_correction(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_CHARS {
        return false;
    }
    words(text).iter().any(|w| CUES.contains(&w.as_str()))
}

/// A word's stem, crudely: common endings cut.
fn stem(word: &str) -> String {
    for suffix in ["ing", "ed", "es", "s"] {
        if let Some(stem) = word.strip_suffix(suffix)
            && stem.chars().count() >= 3
        {
            return stem.to_owned();
        }
    }
    word.to_owned()
}

/// The content words of a correction.
pub fn normalize(text: &str) -> BTreeSet<String> {
    words(text)
        .into_iter()
        .filter(|w| !CUES.contains(&w.as_str()) && !STOP.contains(&w.as_str()))
        .filter(|w| w.chars().count() > 1)
        .map(|w| stem(&w))
        .collect()
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let shared = a.intersection(b).count();
    let all = a.union(b).count();
    if all == 0 {
        0.0
    } else {
        shared as f64 / all as f64
    }
}

struct Cluster {
    words: BTreeSet<String>,
    /// The texts, with the session each was said in.
    said: Vec<(String, String)>,
}

/// The corrections recurring across sessions, from each session's prompts
/// in the order sent.
pub fn suggest(sessions: &[(String, Vec<String>)]) -> Vec<RuleSuggestion> {
    let mut clusters: Vec<Cluster> = Vec::new();
    for (session, prompts) in sessions {
        // The first prompt starts the work; later ones answer a turn.
        for text in prompts.iter().skip(1).filter(|t| is_correction(t)) {
            let words = normalize(text);
            if words.is_empty() {
                continue;
            }
            let text = text.trim().to_owned();
            match (clusters.iter_mut()).find(|c| jaccard(&c.words, &words) >= SIMILAR) {
                Some(c) => c.said.push((session.clone(), text)),
                None => clusters.push(Cluster {
                    words,
                    said: vec![(session.clone(), text)],
                }),
            }
        }
    }
    let mut out: Vec<RuleSuggestion> = clusters
        .into_iter()
        .filter_map(|c| {
            let sessions: BTreeSet<&str> = c.said.iter().map(|(s, _)| s.as_str()).collect();
            if sessions.len() < MIN_SESSIONS {
                return None;
            }
            let mut texts: Vec<String> = Vec::new();
            for (_, t) in &c.said {
                if !texts.iter().any(|k| k.eq_ignore_ascii_case(t)) {
                    texts.push(t.clone());
                }
            }
            texts.sort_by_key(|t| t.chars().count());
            let text = texts.remove(0);
            texts.truncate(EXAMPLES);
            Some(RuleSuggestion {
                text,
                sessions: sessions.len() as u32,
                examples: texts,
            })
        })
        .collect();
    out.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(a.text.cmp(&b.text)));
    out.truncate(LISTED);
    out
}

/// The sessions whose directory is `dir` or below it.
const IN_DIR: &str = "(cwd = ?1 OR substr(cwd, 1, length(?1) + 1) = ?1 || '/')";

/// Each of the sessions run in `dirs`, with the prompts it was sent in
/// order, the oldest session first.
fn history(db: &Connection, dirs: &[String]) -> rusqlite::Result<Vec<(String, Vec<String>)>> {
    let mut ids: Vec<(i64, String)> = Vec::new();
    let mut stmt = db.prepare(&format!(
        "SELECT session_id, created_at FROM sessions WHERE {IN_DIR}"
    ))?;
    for dir in dirs {
        let rows = stmt.query_map([dir], |r| Ok((r.get::<_, i64>(1)?, r.get::<_, String>(0)?)))?;
        for row in rows {
            let row = row?;
            if !ids.iter().any(|(_, id)| *id == row.1) {
                ids.push(row);
            }
        }
    }
    ids.sort();
    let mut prompts =
        db.prepare("SELECT text FROM prompt_history WHERE session_id = ?1 ORDER BY seq")?;
    let mut out = Vec::new();
    for (_, id) in ids {
        let texts = prompts
            .query_map([&id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.push((id, texts));
    }
    Ok(out)
}

/// The directories `project`'s sessions ran in: its root, the worktrees
/// it has, and those it merged and removed.
fn dirs(db: &Connection, project: &ProjectId, live: Vec<String>) -> rusqlite::Result<Vec<String>> {
    let mut out = live;
    let mut add = |sql: &str| -> rusqlite::Result<()> {
        let mut stmt = db.prepare(sql)?;
        for dir in stmt.query_map([&project.0], |r| r.get::<_, String>(0))? {
            let dir = dir?;
            if !out.contains(&dir) {
                out.push(dir);
            }
        }
        Ok(())
    };
    add("SELECT root FROM projects WHERE project_id = ?1")?;
    add("SELECT DISTINCT worktree FROM landings WHERE project_id = ?1")?;
    Ok(out)
}

type Kept = HashMap<ProjectId, (i64, Vec<RuleSuggestion>)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Answers [`FetchReq::RuleSuggestions`](rampant_protocol::FetchReq::RuleSuggestions).
pub(crate) fn fetch(
    shared: &Shared,
    project: &ProjectId,
    fresh: bool,
) -> Result<FetchBody, FetchError> {
    let now = now_ms();
    if !fresh
        && let Some((at, suggestions)) = kept().lock().unwrap().get(project)
        && now - at < KEPT_MS
    {
        return Ok(FetchBody::RuleSuggestions {
            suggestions: suggestions.clone(),
        });
    }
    let live: Vec<String> = match crate::worktree::catalog_of(shared, project, None) {
        Ok(Some(catalog)) => (catalog.worktrees.iter())
            .map(|w| w.path.to_string_lossy().into_owned())
            .collect(),
        _ => Vec::new(),
    };
    let internal = |e: rusqlite::Error| FetchError::Internal {
        message: e.to_string(),
    };
    let sessions = {
        let db = shared.db();
        let dirs = dirs(&db, project, live).map_err(internal)?;
        history(&db, &dirs).map_err(internal)?
    };
    let suggestions = suggest(&sessions);
    kept()
        .lock()
        .unwrap()
        .insert(project.clone(), (now, suggestions.clone()));
    Ok(FetchBody::RuleSuggestions { suggestions })
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;

    fn s(id: &str, prompts: &[&str]) -> (String, Vec<String>) {
        (id.into(), prompts.iter().map(|p| p.to_string()).collect())
    }

    /// Four sessions of a project: three told off unwrap, two told off
    /// mocks, and first prompts that look like corrections but start work.
    fn fixture() -> Vec<(String, Vec<String>)> {
        vec![
            s(
                "s1",
                &[
                    "Don't touch the login page, fix the parser",
                    "done?",
                    "Don't use unwrap in library code",
                    "Stop mocking the database in tests",
                ],
            ),
            s(
                "s2",
                &[
                    "Add a CSV export",
                    "No, stop using unwrap() in the library, return an error instead",
                ],
            ),
            s(
                "s3",
                &[
                    "Don't touch the login page, fix the parser",
                    "never unwrap in library code!",
                    "don't mock the database in tests",
                ],
            ),
            s("s4", &["Rename the module", "looks good, thanks"]),
        ]
    }

    #[test]
    fn corrections_have_cues_and_are_short() {
        assert!(is_correction("Don't use unwrap"));
        assert!(is_correction("that's wrong, use the builder instead"));
        assert!(!is_correction("looks good, thanks"));
        assert!(!is_correction(&format!("don't {}", "x ".repeat(300))));
    }

    #[test]
    fn normalizing_keeps_content_words() {
        let words = normalize("Don't use unwrap() in the library code!");
        assert_eq!(
            words.into_iter().collect::<Vec<_>>(),
            ["code", "library", "unwrap"]
        );
    }

    #[test]
    fn a_correction_in_three_sessions_is_suggested() {
        let got = suggest(&fixture());
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].text, "never unwrap in library code!");
        assert_eq!(got[0].sessions, 3);
        assert_eq!(got[0].examples.len(), 2);
    }

    #[test]
    fn one_said_in_two_sessions_or_as_a_first_prompt_is_not() {
        let got = suggest(&fixture());
        assert!(!got.iter().any(|g| g.text.contains("mock")), "{got:?}");
        assert!(!got.iter().any(|g| g.text.contains("login")), "{got:?}");
        // Said again in one session doesn't count twice.
        let again = vec![
            s("a", &["go", "don't mock the db", "stop mocking the db"]),
            s("b", &["go", "never mock the db"]),
        ];
        assert!(suggest(&again).is_empty());
    }

    #[test]
    fn history_reads_a_projects_sessions_prompts_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join(crate::db::DB_FILE)).unwrap();
        for (id, cwd, at) in [
            ("s1", "/code/alpha", 1),
            ("s2", "/code/alpha-wt/x", 2),
            ("s3", "/code/beta", 3),
        ] {
            db.execute(
                "INSERT INTO sessions (session_id, profile_id, cwd, created_at) \
                 VALUES (?1, 'default', ?2, ?3)",
                params![id, cwd, at],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO projects (project_id, common_git_dir, root, name, created_at) \
             VALUES ('p', '/code/alpha/.git', '/code/alpha', 'alpha', 0)",
            [],
        )
        .unwrap();
        for (id, text) in [
            ("s1", "first"),
            ("s1", "second"),
            ("s2", "one"),
            ("s3", "x"),
        ] {
            crate::prompts::remember(&db, id, text).unwrap();
        }
        let p = ProjectId("p".into());
        let dirs = dirs(&db, &p, vec!["/code/alpha-wt/x".into()]).unwrap();
        let got = history(&db, &dirs).unwrap();
        assert_eq!(got, [s("s1", &["first", "second"]), s("s2", &["one"])]);
    }
}
