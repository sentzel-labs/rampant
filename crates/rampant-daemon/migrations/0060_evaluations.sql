-- Independent evaluations (crate::evaluator): a fresh session that judged
-- a worktree's change, at the tree of its files then, from the task, the
-- evidence and the diff. `verdict` is NULL while it runs, else approve,
-- reject or escalate; `fed_back` is 1 once a rejection's reasons were sent
-- to the worker.
CREATE TABLE evaluations (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL,
    worktree TEXT NOT NULL,
    tree_id TEXT NOT NULL,
    head TEXT,
    worker_session TEXT,
    evaluator_session TEXT NOT NULL UNIQUE,
    harness TEXT NOT NULL,
    model TEXT,
    verdict TEXT,
    reasons TEXT NOT NULL DEFAULT '',
    fed_back INTEGER NOT NULL DEFAULT 0,
    started_ms INTEGER NOT NULL,
    finished_ms INTEGER
);
CREATE INDEX evaluations_worktree ON evaluations (worktree, tree_id);
