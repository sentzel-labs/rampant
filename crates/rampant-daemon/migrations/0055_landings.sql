-- Each merge rampantd made of a worktree's branch into its base, for
-- outcome metrics (`rampant ctl metrics`). `head` is the base's commit
-- after the merge, whose first `commits` first-parent commits are the ones
-- it landed. `started_at` is when work in the worktree began: its first
-- session's creation, at merge time. The session and harness are of the
-- agent that asked for the merge, else the worktree's first session.
CREATE TABLE landings (
  id          INTEGER PRIMARY KEY,
  project_id  TEXT NOT NULL,
  worktree    TEXT NOT NULL,
  branch      TEXT NOT NULL,
  into_branch TEXT NOT NULL,
  head        TEXT NOT NULL,
  commits     INTEGER NOT NULL,
  session_id  TEXT,
  harness     TEXT,
  started_at  INTEGER,
  merged_at   INTEGER NOT NULL
);
CREATE INDEX landings_by_project ON landings (project_id, merged_at);
