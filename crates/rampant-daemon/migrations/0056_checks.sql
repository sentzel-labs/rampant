-- The check ladder (crate::checks): each run of a check of a project's
-- `checks` in one of its checkouts, the per-test results read from its
-- output, the tests found flaky, and how an agent's rounds of them stand.

-- One run of one check. `round_id` groups the checks one pass of the ladder
-- ran, cheapest first, up to the first that failed.
CREATE TABLE check_runs (
    run_id TEXT PRIMARY KEY NOT NULL,
    round_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    -- The checkout's path.
    worktree TEXT NOT NULL,
    -- The agent whose turn's end ran it; NULL in the merge gate.
    session_id TEXT,
    -- 'turn-end' or 'merge'.
    trigger TEXT NOT NULL,
    -- HEAD, NULL on an unborn branch.
    commit_id TEXT,
    -- The tree of the checkout's files, what isn't committed included:
    -- runs on one tree ran on the same code.
    tree_id TEXT NOT NULL,
    check_name TEXT NOT NULL,
    -- NULL when it timed out, was stopped or couldn't start.
    exit_code INTEGER,
    -- 'pass', 'fail', or 'quarantined': failed, but only by quarantined
    -- tests.
    outcome TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    -- Its whole output, in the channel's data directory.
    output_path TEXT
);
CREATE INDEX check_runs_tree ON check_runs (project_id, tree_id, check_name);
CREATE INDEX check_runs_worktree ON check_runs (worktree, started_ms);
CREATE INDEX check_runs_round ON check_runs (round_id);

-- A test's result in a run, where its output (nextest, libtest) or JUnit
-- report said.
CREATE TABLE check_tests (
    run_id TEXT NOT NULL REFERENCES check_runs (run_id) ON DELETE CASCADE,
    test TEXT NOT NULL,
    -- 'pass', 'fail' or 'skip'.
    outcome TEXT NOT NULL,
    PRIMARY KEY (run_id, test)
);

-- What both failed and passed on one tree. A test (`test` not empty) is
-- quarantined until released; a check without per-test results (`test`
-- empty) is only marked.
CREATE TABLE check_flakes (
    project_id TEXT NOT NULL,
    check_name TEXT NOT NULL,
    test TEXT NOT NULL,
    tree_id TEXT NOT NULL,
    since_ms INTEGER NOT NULL,
    PRIMARY KEY (project_id, check_name, test)
);

-- How an agent's turn-end rounds stand.
CREATE TABLE check_rounds (
    session_id TEXT PRIMARY KEY NOT NULL,
    worktree TEXT NOT NULL,
    -- The turn end last checked, as `run:n`.
    checked_turn TEXT,
    -- Failed rounds in a row.
    failed INTEGER NOT NULL DEFAULT 0,
    -- When the cap was reached and the agent stopped hearing of failures;
    -- NULL unless it needs a human.
    needs_human_ms INTEGER,
    -- The check that failed last.
    last_check TEXT,
    updated_ms INTEGER NOT NULL
);
