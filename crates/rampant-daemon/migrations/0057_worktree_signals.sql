-- The reward-hacking signals last found on each worktree's changes since
-- its base (crate::signals): a JSON array of WorktreeSignal, empty when
-- the check found none. `head` is the commit checked, `checked_ms` when.
CREATE TABLE worktree_signals (
    path TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    head TEXT,
    signals TEXT NOT NULL,
    checked_ms INTEGER NOT NULL
);
CREATE INDEX worktree_signals_project ON worktree_signals (project_id);
