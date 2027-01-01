use std::process::Command;

use super::*;

const T0: i64 = 1_700_000_000; // seconds

fn run(root: &Path, at: i64, args: &[&str]) -> String {
    let date = format!("@{at} +0000");
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path, at: i64, file: &str, text: &str) -> String {
    std::fs::write(root.join(file), text).unwrap();
    run(root, at, &["add", file]);
    run(root, at, &["commit", "-qm", &format!("change {file}")]);
    run(root, at, &["rev-parse", "HEAD"])
}

fn db() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::open(&dir.path().join("test.sqlite")).unwrap();
    (dir, db)
}

#[test]
fn reverted_shas_reads_git_reverts_wording() {
    let msg = "Revert \"x\"\n\nThis reverts commit ABCDEF1234567.\n\nThis reverts commit 12.";
    assert_eq!(reverted_shas(msg), ["abcdef1234567"]);
}

#[test]
fn judge_finds_reverts_and_rework_within_a_week() {
    let c = |sha: &str, at: i64, reverts: &[&str], files: &[&str]| Commit {
        sha: sha.into(),
        at: at * 1000,
        reverts: reverts.iter().map(|s| s.to_string()).collect(),
        files: files.iter().map(|s| s.to_string()).collect(),
    };
    let landed = [c("aaa111", T0, &[], &["a.rs", "b.rs"])];
    let merged = T0 * 1000;
    let day = 86_400;
    let base = [
        c("ccc333", T0 + 8 * day, &[], &["b.rs"]), // too late
        c("bbb222", T0 + 2 * day, &["aaa1"], &["a.rs", "z.rs"]),
        c("aaa111", T0, &[], &["a.rs", "b.rs"]),
        c("old000", T0 - 10, &[], &["b.rs"]), // before the merge
    ];
    assert_eq!(
        judge(&landed, &base, merged),
        After {
            reverted: true,
            rework_files: 1
        }
    );
    assert_eq!(judge(&landed, &base[2..], merged), After::default());
}

/// Two merges on a real repository: the first is reverted and reworked, the
/// second is left alone. Landings come from the database as [`record`]
/// writes them; tokens and CI notices from their worktrees' sessions.
#[test]
fn synthetic_history_gives_expected_numbers() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    run(root, T0, &["init", "-q", "-b", "main"]);
    commit(root, T0, "base.txt", "0");
    let day = 86_400;
    // Merge 1: lands two commits touching a.txt and b.txt at T0 + 1 day.
    commit(root, T0 + day, "a.txt", "1");
    let m1 = commit(root, T0 + day, "b.txt", "1");
    // Merge 2: lands c.txt at T0 + 2 days.
    let m2 = commit(root, T0 + 2 * day, "c.txt", "1");
    // Rework of b.txt 3 days after merge 1, and a revert of merge 1's first
    // commit.
    commit(root, T0 + 4 * day, "b.txt", "2");
    let first = run(root, T0, &["rev-parse", &format!("{m1}~1")]);
    run(root, T0 + 5 * day, &["revert", "--no-edit", &first]);

    let (_dir, db) = db();
    db.execute(
        "INSERT INTO projects (project_id, common_git_dir, root, name, created_at) \
         VALUES ('p', '/g', ?1, 'proj', 0)",
        [root.to_str().unwrap()],
    )
    .unwrap();
    for (id, cwd, harness, created) in [
        ("s1", "/wt/one", "claude", T0 * 1000 - 3_600_000),
        ("s2", "/wt/two/sub", "pi", T0 * 1000 + day * 1000),
    ] {
        db.execute(
            "INSERT INTO sessions (session_id, profile_id, cwd, created_at, harness) \
             VALUES (?1, 'default', ?2, ?3, ?4)",
            params![id, cwd, created, harness],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO chat_usage (session_id, run, out_offset, model, open, at_ms, input, \
         cache_read, cache_write, output, cost_usd) VALUES ('s1', 1, 0, 'm', 0, 0, 10, 20, 30, 40, 1.5)",
        [],
    )
    .unwrap();
    for at in [1, 2] {
        db.execute("INSERT INTO ci_notices VALUES ('s1', ?1, 'ci')", [at])
            .unwrap();
    }
    let land = |worktree: &str, head: &str, commits, at: i64| {
        insert(
            &db,
            &Landing {
                project: "p".into(),
                worktree: worktree.into(),
                branch: "b".into(),
                into: "main".into(),
                head: head.into(),
                commits,
                from: None,
                merged_at: at * 1000,
            },
        )
        .unwrap()
    };
    land("/wt/one", &m1, 2, T0 + day);
    land("/wt/two", &m2, 1, T0 + 2 * day);

    let now = (T0 + 6 * day) * 1000;
    let since = now - 7 * DAY_MS;
    let merges = merges(&db, None, since).unwrap();
    assert_eq!(merges.len(), 2);
    let refs: Vec<&Merge> = merges.iter().collect();
    let after = history_after(&Tools::inherit(), root, &refs, now).unwrap();
    let report = report(&merges, &after, &project_roots(&db).unwrap(), 7, since);

    let p = &report.projects[0];
    assert_eq!(p.name, "proj");
    let t = &p.total;
    assert_eq!(t.merges, 2);
    assert_eq!(t.reverted, 1);
    assert_eq!(t.reworked, 1);
    // b.txt reworked, a.txt changed back by the revert.
    assert_eq!(t.rework_files, 2);
    assert_eq!(t.ci_rounds, 2);
    assert_eq!(t.tokens, 100);
    assert_eq!(t.cost_usd, Some(1.5));
    assert_eq!(t.escalations, None);
    // Lead times: 1 day + 1 hour, and 1 day.
    assert_eq!(t.lead_median_ms, Some(day * 1000 + 1_800_000));
    let harnesses: Vec<(&str, u32, u32)> = (p.by_harness.iter())
        .map(|(h, o)| (h.as_str(), o.merges, o.reverted))
        .collect();
    assert_eq!(harnesses, [("claude", 1, 1), ("pi", 1, 0)]);
    assert_eq!(p.weeks.len(), 1);
    assert_eq!(p.weeks[0].merges, 2);

    // A window after both merges has none.
    assert!(merges_after(&db, now).is_empty());
}

fn merges_after(db: &Connection, since: i64) -> Vec<Merge> {
    merges(db, None, since).unwrap()
}
