-- The factory ledger (crate::ledger): each project's tasks for agents, the
-- tasks each comes after, and the worktree and session its worker got.
-- `state` is ready, running, needs_human, blocked, done or dropped.
CREATE TABLE ledger_tasks (
  task_id     INTEGER PRIMARY KEY,
  project_id  TEXT NOT NULL,
  title       TEXT NOT NULL,
  body        TEXT NOT NULL DEFAULT '',
  accept      TEXT NOT NULL DEFAULT '',
  priority    INTEGER NOT NULL DEFAULT 0,
  state       TEXT NOT NULL,
  -- Why it needs a human, or was dropped.
  note        TEXT,
  worktree    TEXT,
  session_id  TEXT,
  -- A retry's note, for the worker once the dispatcher sends it back.
  retry_note  TEXT,
  added_by    TEXT,
  created_ms  INTEGER NOT NULL,
  updated_ms  INTEGER NOT NULL,
  -- When its worker last started or was sent back to it.
  started_ms  INTEGER,
  finished_ms INTEGER
);
CREATE INDEX ledger_tasks_by_state ON ledger_tasks (project_id, state);

CREATE TABLE ledger_deps (
  task_id  INTEGER NOT NULL REFERENCES ledger_tasks (task_id),
  after_id INTEGER NOT NULL REFERENCES ledger_tasks (task_id),
  PRIMARY KEY (task_id, after_id)
);
