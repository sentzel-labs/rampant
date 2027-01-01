-- Evidence bundles (crate::evidence): what the check, signal, CI and usage
-- tables don't already keep of a worktree's change.

-- A worktree's diff against the merge base with its base, as last
-- measured (after an agent's turn, and before a merge). `files` is a JSON
-- array of FileStat.
CREATE TABLE evidence_diffs (
    path TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    branch TEXT,
    base TEXT NOT NULL,
    head TEXT,
    files TEXT NOT NULL,
    at_ms INTEGER NOT NULL
);

-- Screenshots rampantd took for a session, copied into its data
-- directory. `cwd` is the session's directory when it was taken.
CREATE TABLE evidence_artifacts (
    id INTEGER PRIMARY KEY,
    cwd TEXT NOT NULL,
    session_id TEXT,
    kind TEXT NOT NULL,
    path TEXT NOT NULL,
    at_ms INTEGER NOT NULL
);
CREATE INDEX evidence_artifacts_cwd ON evidence_artifacts (cwd);

-- The evidence of a worktree as a merge of it froze it, a JSON Evidence,
-- so that it outlives the worktree.
CREATE TABLE evidence_snapshots (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL,
    worktree TEXT NOT NULL,
    head TEXT NOT NULL,
    merged_at INTEGER NOT NULL,
    evidence TEXT NOT NULL
);
CREATE INDEX evidence_snapshots_worktree ON evidence_snapshots (worktree, merged_at);
