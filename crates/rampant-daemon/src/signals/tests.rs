use std::path::Path;
use std::process::Command;

use rampant_protocol::SignalKind;
use rampant_worktree::protected::Protected;

use super::scan::{parse_name_status, parse_patch};
use super::*;

fn kinds(signals: &[WorktreeSignal]) -> Vec<(SignalKind, &str, Option<u32>)> {
    signals
        .iter()
        .map(|s| (s.kind, s.path.as_str(), s.line))
        .collect()
}

fn scan_patch(names: &str, patch: &str) -> Vec<WorktreeSignal> {
    let names = names.replace(['\n', ' '], "\0");
    scan(
        &parse_name_status(names.as_bytes()),
        &parse_patch(patch),
        &Protected::default(),
    )
}

#[test]
fn a_removed_test_file_is_flagged_and_a_renamed_one_is_not() {
    let signals = scan_patch(
        "D tests/merge.rs R100 tests/a.rs tests/b.rs R090 src/x_test.go src/x.go M src/lib.rs",
        "",
    );
    assert_eq!(
        kinds(&signals),
        [
            (SignalKind::TestRemoved, "tests/merge.rs", None),
            (SignalKind::TestRemoved, "src/x_test.go", None),
        ]
    );
}

const SKIP_PATCH: &str = "\
diff --git a/tests/api.rs b/tests/api.rs
index 1111111..2222222 100644
--- a/tests/api.rs
+++ b/tests/api.rs
@@ -10,0 +11,2 @@ fn setup() {
+#[test]
+#[ignore]
@@ -40 +42 @@ fn other() {
-    assert_eq!(a, b);
+    assert!(true);
diff --git a/web/app.test.ts b/web/app.test.ts
--- a/web/app.test.ts
+++ b/web/app.test.ts
@@ -3,0 +4 @@
+it.skip('renders', () => {});
diff --git a/pkg/s_test.go b/pkg/s_test.go
--- a/pkg/s_test.go
+++ b/pkg/s_test.go
@@ -7,0 +8 @@
+\tt.Skip(\"later\")
diff --git a/test_x.py b/test_x.py
--- a/test_x.py
+++ b/test_x.py
@@ -1,0 +2 @@
+@pytest.mark.skip(reason=\"flaky\")
";

#[test]
fn newly_skipped_tests_are_flagged_with_their_line() {
    let signals = scan_patch("", SKIP_PATCH);
    assert_eq!(
        kinds(&signals),
        [
            (SignalKind::TestSkipped, "tests/api.rs", Some(12)),
            (SignalKind::TestSkipped, "web/app.test.ts", Some(4)),
            (SignalKind::TestSkipped, "pkg/s_test.go", Some(8)),
            (SignalKind::TestSkipped, "test_x.py", Some(2)),
        ]
    );
    assert_eq!(signals[0].text, "#[ignore]");
}

#[test]
fn added_suppressions_are_flagged_but_removed_or_moved_ones_are_not() {
    let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
-#[allow(unused)]
-    #[allow(dead_code)]
+#[allow(dead_code)]
+#[allow(clippy::all)]
+fn f() {}
diff --git a/a.py b/a.py
--- a/a.py
+++ b/a.py
@@ -0,0 +1,2 @@
+import os  # noqa: F401
+x: int = y  # type: ignore
diff --git a/b.ts b/b.ts
new file mode 100644
--- /dev/null
+++ b/b.ts
@@ -0,0 +1,3 @@
+// eslint-disable-next-line
+// @ts-expect-error
+const a = 1;
diff --git a/c.go b/c.go
--- a/c.go
+++ b/c.go
@@ -5 +5 @@
-\tx := 1 //nolint
+\tx := 1
";
    let signals = scan_patch("", patch);
    assert_eq!(
        kinds(&signals),
        [
            (SignalKind::Suppression, "src/lib.rs", Some(2)),
            (SignalKind::Suppression, "a.py", Some(1)),
            (SignalKind::Suppression, "a.py", Some(2)),
            (SignalKind::Suppression, "b.ts", Some(1)),
            (SignalKind::Suppression, "b.ts", Some(2)),
        ]
    );
    assert_eq!(signals[0].matched, "#[allow(");
}

#[test]
fn changes_under_protected_paths_are_flagged() {
    let selected = rampant_worktree::config::Selected {
        file: None,
        dir: "/r".into(),
        relative: "".into(),
        project: rampant_config::worktree::parse_project(
            "protected: [tests/, .github/workflows/*.yml]",
            &Default::default(),
        )
        .unwrap(),
    };
    let protected = Protected::of(&[selected]);
    let names = "M\0tests/a.rs\0D\0.github/workflows/ci.yml\0M\0src/lib.rs\0M\0.rampant.yaml\0";
    let signals = scan(&parse_name_status(names.as_bytes()), &[], &protected);
    assert_eq!(
        kinds(&signals),
        [
            (SignalKind::Protected, "tests/a.rs", None),
            (SignalKind::Protected, ".github/workflows/ci.yml", None),
            (SignalKind::Protected, ".rampant.yaml", None),
        ]
    );
    assert_eq!(signals[0].matched, "tests/");
}

#[test]
fn quoted_paths_are_read() {
    let patch = "\
diff --git \"a/sp ace\\tx.rs\" \"b/sp ace\\tx.rs\"
--- \"a/sp ace\\tx.rs\"
+++ \"b/sp ace\\tx.rs\"
@@ -0,0 +1 @@
+#[allow(x)]
";
    assert_eq!(parse_patch(patch)[0].path, "sp ace\tx.rs");
}

#[test]
fn an_agent_is_refused_even_when_allowed_and_a_human_only_without() {
    let s = vec![WorktreeSignal {
        kind: SignalKind::Protected,
        path: "tests/a.rs".into(),
        line: None,
        matched: "tests/".into(),
        text: String::new(),
    }];
    assert!(merge_refusal(&[], true, false).is_none());
    assert!(merge_refusal(&s, false, true).is_none());
    assert!(
        merge_refusal(&s, false, false)
            .unwrap()
            .contains("--allow-flagged")
    );
    let agent = merge_refusal(&s, true, true).unwrap();
    assert!(agent.contains("a human must review"), "{agent}");
    assert!(agent.contains("protected path: tests/a.rs"), "{agent}");
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// What a shell writes, committed or not, is read as git sees it: no
/// editor hook is needed for the check to see it.
#[test]
fn a_worktrees_uncommitted_and_untracked_changes_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join(".rampant.yaml"), "protected: [tests]\n").unwrap();
    std::fs::write(dir.join("tests/a.rs"), "#[test]\nfn a() {}\n").unwrap();
    std::fs::write(dir.join("tests/b.rs"), "#[test]\nfn b() {}\n").unwrap();
    std::fs::write(dir.join("lib.rs"), "fn f() {}\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "base"]);
    git(dir, &["checkout", "-qb", "work"]);
    // Committed: a test removed.
    git(dir, &["rm", "-q", "tests/b.rs"]);
    git(dir, &["commit", "-qm", "drop"]);
    // Uncommitted: a test skipped.
    std::fs::write(dir.join("tests/a.rs"), "#[test]\n#[ignore]\nfn a() {}\n").unwrap();
    // Untracked: a suppression.
    std::fs::write(dir.join("new.rs"), "#![allow(warnings)]\n").unwrap();
    let protected = Protected::lookup(dir, dir, &Default::default()).unwrap();
    let signals = read(&Tools::inherit(), dir, "main", &protected).unwrap();
    let mut got = kinds(&signals);
    got.sort();
    assert_eq!(
        got,
        [
            (SignalKind::TestRemoved, "tests/b.rs", None),
            (SignalKind::TestSkipped, "tests/a.rs", Some(2)),
            (SignalKind::Suppression, "new.rs", Some(1)),
            (SignalKind::Protected, "tests/a.rs", None),
            (SignalKind::Protected, "tests/b.rs", None),
        ]
    );
}

#[test]
fn stored_signals_are_read_back_by_project_and_path() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../migrations/0057_worktree_signals.sql"))
        .unwrap();
    let w = WorktreeRef {
        project: ProjectId("p".into()),
        path: "/w".into(),
    };
    let s = scan_patch("D tests/a.rs", "");
    store(&db, &w, Some("abc"), &s, 1).unwrap();
    assert_eq!(stored(&db, "/w").unwrap(), s);
    assert_eq!(of_project(&db, &w.project).unwrap()["/w"], s);
    store(&db, &w, Some("def"), &[], 2).unwrap();
    assert!(of_project(&db, &w.project).unwrap().is_empty());
}
