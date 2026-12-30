//! The panel in the app, its fetches answered by hand: what it asks
//! rampantd and in what order, the tree and the diff drawn, comments
//! written and sent as one prompt, a discard asked about and done, the
//! timeline stepping through commits, find, and file mode.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_model::Hunk;
use rampant_protocol::{
    ActResult, Action, ChangeScope, ChangedFile, Changes, Created, Discard, FetchBody, FetchId,
    FetchReq, FilePatch, GitAct, GitDone, GitState, HistoryBase, HistoryCommit, Rejection,
    SeenFile, SendMode, SessionStatus, WorktreeHistory, WorktreeRef,
};

use crate::app::tests::connected;
use crate::app::{App, Effect};
use crate::event::Event;
use crate::sidebar::Item;
use crate::testing::{project, session, sid, worktree};

const W: u16 = 140;
const H: u16 = 30;

fn at(path: &str) -> WorktreeRef {
    WorktreeRef {
        project: rampant_protocol::ProjectId("p1".into()),
        path: path.into(),
    }
}

struct Harness {
    app: App,
    next: u32,
    /// The fetches sent and not answered, with their IDs.
    out: Vec<(FetchId, FetchReq)>,
    acts: Vec<(rampant_model::ActionId, Action)>,
}

impl Harness {
    fn new() -> Self {
        Self::with("/a", SessionStatus::Idle {})
    }

    /// The panel on the worktree at `path`, opened from the sidebar with
    /// the prefix's `d`, an agent there `status`.
    fn with(path: &str, status: SessionStatus) -> Self {
        let app = connected(vec![
            project("p1", "alpha"),
            worktree("p1", path, Some("feature"), false),
            session(1, Some(("p1", path)), "fix the bug", status),
        ]);
        let mut h = Self {
            app,
            next: 100,
            out: Vec::new(),
            acts: Vec::new(),
        };
        assert!(h.app.sidebar.select(Item::Worktree(at(path))));
        h.out.clear();
        h.key(KeyCode::Char('f'), KeyModifiers::CONTROL);
        h.key(KeyCode::Char('d'), KeyModifiers::NONE);
        // Over the tabs, for the room.
        h.command(rampant_keymap::Cmd::MaximiseChanges);
        // Only the panel's own fetches count.
        h.out.retain(|(_, r)| {
            matches!(
                r,
                FetchReq::GitState { .. }
                    | FetchReq::FilesMoved { .. }
                    | FetchReq::Changes { .. }
                    | FetchReq::WorktreeHistory { .. }
                    | FetchReq::ChangedFile { .. }
            )
        });
        h
    }

    fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Fetch(req) => {
                    let id = FetchId(self.next);
                    self.next += 1;
                    self.app.fetch_sent(id, &req);
                    self.out.push((id, req));
                }
                Effect::Act { id, action } => self.acts.push((id, action)),
                _ => {}
            }
        }
    }

    fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let event = Event::Key(KeyEvent::new(code, modifiers));
        let effects = self.app.update(event, Instant::now());
        self.take(effects);
    }

    fn command(&mut self, cmd: rampant_keymap::Cmd) {
        let mut out = crate::views::Out::default();
        out.ui(crate::views::Ui::Command(cmd));
        let effects = self.app.apply(out);
        self.take(effects);
    }

    fn press(&mut self, c: char) {
        let shift = match c.is_uppercase() {
            true => KeyModifiers::SHIFT,
            false => KeyModifiers::NONE,
        };
        self.key(KeyCode::Char(c), shift);
    }

    fn typed(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    fn asked(&mut self, pick: impl Fn(&FetchReq) -> bool) -> Option<(FetchId, FetchReq)> {
        let at = self.out.iter().position(|(_, r)| pick(r))?;
        Some(self.out.remove(at))
    }

    fn answer(&mut self, id: FetchId, body: FetchBody) {
        let now = Instant::now();
        let fetched = rampant_client::Event::Fetched {
            req: id,
            body: Ok(body),
        };
        let effects = self.app.update(Event::Sync(fetched), now);
        self.take(effects);
        let effects = self.app.flush(now);
        self.take(effects);
    }

    /// Answers the fetch `pick` takes with `body`.
    fn reply(&mut self, pick: impl Fn(&FetchReq) -> bool, body: FetchBody) -> FetchReq {
        let (id, req) = (self.asked(pick)).unwrap_or_else(|| panic!("not asked: {:?}", self.out));
        self.answer(id, body);
        req
    }

    fn ack(&mut self, id: rampant_model::ActionId, result: ActResult) {
        let now = Instant::now();
        let ack = rampant_client::Event::Ack {
            action_id: id,
            result,
        };
        let effects = self.app.update(Event::Sync(ack), now);
        self.take(effects);
        let effects = self.app.flush(now);
        self.take(effects);
    }

    fn screen(&self) -> String {
        crate::screen(&self.app, W, H)
    }

    fn message(&self) -> Option<String> {
        self.app.messages.current().map(|m| m.text.clone())
    }

    /// Answers the state, the history and the list, and the patches of
    /// `patches`.
    fn read(&mut self, history: WorktreeHistory, changes: Changes, patches: &[(&str, FilePatch)]) {
        self.reply(is_state, told(state()));
        self.reply(
            is_history,
            FetchBody::WorktreeHistory {
                history: Box::new(history),
            },
        );
        self.reply(is_listing, FetchBody::Changes { changes });
        for (path, patch) in patches {
            let path = path.to_string();
            self.reply(
                |r| matches!(r, FetchReq::ChangedFile { path: p, .. } if *p == path),
                FetchBody::ChangedFile {
                    patch: patch.clone(),
                },
            );
        }
    }
}

fn told(state: GitState) -> FetchBody {
    FetchBody::GitState {
        state: Box::new(state),
        moved: Some(1),
    }
}

fn is_state(r: &FetchReq) -> bool {
    matches!(r, FetchReq::GitState { .. })
}

fn is_history(r: &FetchReq) -> bool {
    matches!(r, FetchReq::WorktreeHistory { .. })
}

fn is_listing(r: &FetchReq) -> bool {
    matches!(r, FetchReq::Changes { .. })
}

fn is_patch(r: &FetchReq) -> bool {
    matches!(r, FetchReq::ChangedFile { .. })
}

fn done() -> ActResult {
    ActResult::Done {
        created: None,
        draft_rev: None,
    }
}

fn file(path: &str, status: char, lines: (u64, u64)) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        old_path: None,
        status,
        lines: Some(lines),
        whitespace_only: false,
    }
}

fn hunks(hunks: Vec<Hunk>) -> FilePatch {
    FilePatch::Hunks {
        hunks,
        within: vec!["fn main()".into()],
        truncated: false,
        ends: None,
    }
}

fn hunk(old: u32, new: u32, lines: &[&str]) -> Hunk {
    Hunk {
        old_start: old,
        new_start: new,
        lines: lines.iter().map(|l| (*l).to_owned()).collect(),
    }
}

fn commit(oid: &str, subject: &str) -> HistoryCommit {
    HistoryCommit {
        oid: oid.into(),
        parents: Vec::new(),
        subject: subject.into(),
        body: String::new(),
        body_cut: false,
        author: "Ada".into(),
        authored_ms: 0,
        committed_ms: 0,
        turn: None,
        pushed: false,
        cut_off: false,
    }
}

fn state() -> GitState {
    GitState {
        head: Some("h".repeat(40)),
        branch: Some("feature".into()),
        version: "v1".into(),
        files: vec![SeenFile {
            path: "src/main.rs".into(),
            version: "f1".into(),
        }],
        ..GitState::default()
    }
}

fn history() -> WorktreeHistory {
    WorktreeHistory {
        head: Some("h".repeat(40)),
        branch: Some("feature".into()),
        base: Some(HistoryBase {
            name: "main".into(),
            tip: Some("b".repeat(40)),
            fork: None,
            new: Vec::new(),
            new_total: 0,
            conflicts: None,
            conflicts_total: 0,
        }),
        commits: vec![
            commit(&"c2".repeat(20), "second change"),
            commit(&"c1".repeat(20), "first change"),
        ],
        total: 2,
        uncommitted: Some(rampant_protocol::DiffStat {
            files: 1,
            added: 1,
            deleted: 1,
        }),
        ..WorktreeHistory::default()
    }
}

fn changes() -> Changes {
    Changes {
        files: vec![
            file("src/main.rs", 'M', (1, 1)),
            file("README.md", 'A', (2, 0)),
        ],
        live: true,
        ..Changes::default()
    }
}

fn main_patch() -> FilePatch {
    hunks(vec![hunk(
        1,
        1,
        &[" fn main() {", "-    old();", "+    new();", " }"],
    )])
}

fn reqs(h: &Harness) -> Vec<FetchReq> {
    h.out.iter().map(|(_, r)| r.clone()).collect()
}

#[test]
fn it_reads_the_state_before_the_history_and_the_files() {
    let mut h = Harness::new();
    assert_eq!(
        reqs(&h),
        [
            FetchReq::GitState { worktree: at("/a") },
            FetchReq::FilesMoved {
                worktree: at("/a"),
                seen: 0
            },
        ]
    );
    h.reply(
        is_state,
        FetchBody::GitState {
            state: Box::new(state()),
            moved: Some(7),
        },
    );
    let reqs = reqs(&h);
    // The wait is asked again past the count the state was read at.
    assert!(
        reqs.contains(&FetchReq::FilesMoved {
            worktree: at("/a"),
            seen: 7
        }),
        "{reqs:?}"
    );
    assert!(reqs.contains(&FetchReq::WorktreeHistory {
        worktree: at("/a"),
        session: None
    }));
    assert!(reqs.contains(&FetchReq::Changes {
        worktree: at("/a"),
        scope: ChangeScope::Branch {},
        turns_of: None,
        ignore_whitespace: false,
    }));
}

#[test]
fn a_change_to_the_files_reads_them_again() {
    let mut h = Harness::new();
    h.read(history(), changes(), &[]);
    h.out.retain(|(_, r)| !is_patch(r));
    h.reply(
        |r| matches!(r, FetchReq::FilesMoved { seen: 1, .. }),
        FetchBody::FilesMoved { moved: 2 },
    );
    let reqs = reqs(&h);
    assert!(reqs.iter().any(is_state), "{reqs:?}");
    assert!(
        reqs.contains(&FetchReq::FilesMoved {
            worktree: at("/a"),
            seen: 2
        }),
        "{reqs:?}"
    );
}

#[test]
fn the_tree_and_the_diff_show_the_files_and_their_lines() {
    let mut h = Harness::new();
    h.read(history(), changes(), &[]);
    // The first file in the tree's order is selected and its patch asked
    // for, with the one beside it.
    let paths: Vec<_> = (h.out.iter())
        .filter_map(|(_, r)| match r {
            FetchReq::ChangedFile { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(paths, ["README.md", "src/main.rs"]);
    h.reply(
        |r| matches!(r, FetchReq::ChangedFile { path, .. } if path == "README.md"),
        FetchBody::ChangedFile {
            patch: hunks(vec![hunk(0, 1, &["+# Alpha", "+Docs."])]),
        },
    );
    let screen = h.screen();
    assert!(screen.contains("Everything since main"), "{screen}");
    assert!(screen.contains("2 files"), "{screen}");
    assert!(screen.contains("A README.md +2 −0"), "{screen}");
    assert!(screen.contains("src/"), "{screen}");
    assert!(screen.contains("M main.rs +1 −1"), "{screen}");
    assert!(screen.contains("+ # Alpha"), "{screen}");
    assert!(screen.contains("second change"), "{screen}");
    // `n` goes on to the next file.
    h.press('n');
    h.reply(
        |r| matches!(r, FetchReq::ChangedFile { path, .. } if path == "src/main.rs"),
        FetchBody::ChangedFile {
            patch: main_patch(),
        },
    );
    let screen = h.screen();
    let line = |text: &str| {
        (screen.lines())
            .find(|l| l.contains(text))
            .unwrap_or_default()
            .to_owned()
    };
    assert!(line("old();").contains("  2     - "), "{screen}");
    assert!(line("new();").contains("      2 + "), "{screen}");
    assert!(line("fn main() {").contains("  1   1   "), "{screen}");
}

/// The panel on the uncommitted changes of `src/main.rs`, its patch read.
fn on_uncommitted(h: &mut Harness) {
    h.read(history(), changes(), &[]);
    h.out.clear();
    h.press('u');
    h.reply(is_state, told(state()));
    let req = h.reply(
        is_listing,
        FetchBody::Changes {
            changes: Changes {
                files: vec![file("src/main.rs", 'M', (1, 1))],
                live: true,
                ..Changes::default()
            },
        },
    );
    assert!(
        matches!(
            req,
            FetchReq::Changes {
                scope: ChangeScope::Uncommitted {},
                ..
            }
        ),
        "{req:?}"
    );
    h.reply(
        is_patch,
        FetchBody::ChangedFile {
            patch: main_patch(),
        },
    );
}

fn uncommitted() -> Harness {
    let mut h = Harness::new();
    on_uncommitted(&mut h);
    h
}

#[test]
fn comments_on_lines_are_sent_as_one_prompt() {
    let mut h = uncommitted();
    // Into the diff, down past the header and the hunk's bar to the
    // removed line, marked, then the added one.
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    assert!(h.screen().contains("Enter comment"), "{}", h.screen());
    h.typed("jjjvj");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("Why rename it?");
    let screen = h.screen();
    assert!(screen.contains(" Comment: Why rename it?"), "{screen}");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    let screen = h.screen();
    assert!(screen.contains("▎ Why rename it?"), "{screen}");
    assert!(screen.contains("1 comment"), "{screen}");
    assert!(screen.contains("→ fix the bug"), "{screen}");

    h.press('S');
    let (id, action) = h.acts.pop().expect("sent");
    let expected = "Review comments on the uncommitted changes:\n\
                    \n\
                    src/main.rs:2 (+1 removed)\n\
                    > -    old();\n\
                    > +    new();\n\
                    Why rename it?\n";
    assert_eq!(
        action,
        Action::Send {
            session: sid(1),
            text: expected.into(),
            attachments: Vec::new(),
            mode: SendMode::Queue,
            consumes_draft_rev: None,
            from: None,
            no_report: false,
        }
    );
    h.ack(id, done());
    assert_eq!(
        h.message().as_deref(),
        Some("Sent 1 comment to fix the bug.")
    );
    assert!(!h.screen().contains("1 comment →"), "{}", h.screen());
}

#[test]
fn a_refused_send_puts_the_comments_back() {
    let mut h = uncommitted();
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.typed("jj");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("keep this");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.press('S');
    let (id, _) = h.acts.pop().expect("sent");
    let reason = Rejection::NotReady {};
    h.ack(id, ActResult::Rejected { reason });
    let message = h.message().unwrap_or_default();
    assert!(message.starts_with("Not sent: "), "{message}");
    assert!(h.screen().contains("1 comment"), "{}", h.screen());
}

#[test]
fn a_comment_can_be_edited_and_deleted() {
    let mut h = uncommitted();
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.typed("jj");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("first");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    // The keys are on the card, under its line: Enter edits it.
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed(" and more");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(h.screen().contains("▎ first and more"), "{}", h.screen());
    h.press('d');
    let screen = h.screen();
    assert!(!screen.contains("first and more"), "{screen}");
    assert!(!screen.contains("1 comment"), "{screen}");
}

#[test]
fn comments_stay_with_the_worktree_while_no_panel_shows_it() {
    let mut h = uncommitted();
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.typed("jj");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("later");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    // Closed and opened again.
    h.key(KeyCode::Char('f'), KeyModifiers::CONTROL);
    h.key(KeyCode::Char('d'), KeyModifiers::NONE);
    h.key(KeyCode::Char('f'), KeyModifiers::CONTROL);
    h.key(KeyCode::Char('d'), KeyModifiers::NONE);
    h.command(rampant_keymap::Cmd::MaximiseChanges);
    assert!(h.screen().contains("1 comment"), "{}", h.screen());
}

#[test]
fn a_discard_is_asked_about_then_names_what_was_seen() {
    let mut h = uncommitted();
    h.press('D');
    let screen = h.screen();
    assert!(
        screen.contains("Discard changes to main.rs?  y yes · n no"),
        "{screen}"
    );
    h.press('n');
    assert!(h.acts.is_empty());
    h.press('D');
    h.press('y');
    let (id, action) = h.acts.pop().expect("asked");
    assert_eq!(
        action,
        Action::Git {
            worktree: at("/a"),
            act: GitAct::Discard {
                head: Some("h".repeat(40)),
                branch: Some("feature".into()),
                what: Discard::Files {
                    files: vec![SeenFile {
                        path: "src/main.rs".into(),
                        version: "f1".into(),
                    }],
                },
            },
        }
    );
    assert!(h.screen().contains("discarding…"), "{}", h.screen());
    h.ack(
        id,
        ActResult::Done {
            created: Some(Created::Git(GitDone::Discarded { files: 1 })),
            draft_rev: None,
        },
    );
    assert_eq!(
        h.message().as_deref(),
        Some("Discarded main.rs · ⇧U undoes")
    );
    // Everything is read again, and the state names the discard to undo.
    let mut after = state();
    after.discard = Some(id);
    h.reply(is_state, told(after));
    h.press('U');
    let (_, action) = h.acts.pop().expect("undo");
    assert_eq!(
        action,
        Action::Git {
            worktree: at("/a"),
            act: GitAct::UndoDiscard { discard: id },
        }
    );
}

#[test]
fn a_hunk_s_bar_discards_that_part() {
    let mut h = uncommitted();
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.press('j');
    let screen = h.screen();
    assert!(
        screen.contains("─ fn main()  Enter discards this part"),
        "{screen}"
    );
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    let screen = h.screen();
    assert!(
        screen.contains("Discard this part (fn main())?"),
        "{screen}"
    );
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    let (_, action) = h.acts.pop().expect("asked");
    let Action::Git {
        act:
            GitAct::Discard {
                what: Discard::Hunk { file, hunk, .. },
                ..
            },
        ..
    } = action
    else {
        panic!("{action:?}");
    };
    assert_eq!(file.path, "src/main.rs");
    assert_eq!(hunk.lines[1], "-    old();");
}

#[test]
fn an_agent_at_work_holds_the_writes_back() {
    let mut h = Harness::with("/a", SessionStatus::Working {});
    on_uncommitted(&mut h);
    h.press('m');
    let screen = h.screen();
    assert!(screen.contains("What can be done"), "{screen}");
    assert!(
        screen.contains("Discard all uncommitted · Claude Code is working"),
        "{screen}"
    );
    // Esc closes the menu; D asks, but nothing is sent while it works.
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    h.press('D');
    h.press('y');
    assert!(h.acts.is_empty());
}

#[test]
fn the_timeline_steps_through_the_commits() {
    let mut h = Harness::new();
    h.read(history(), changes(), &[]);
    h.out.clear();
    // `[` from everything: what is uncommitted, then the newest commit
    // alone.
    h.press('[');
    h.reply(is_state, told(state()));
    let req = h.reply(is_listing, FetchBody::Changes { changes: changes() });
    assert!(
        matches!(
            req,
            FetchReq::Changes {
                scope: ChangeScope::Uncommitted {},
                ..
            }
        ),
        "{req:?}"
    );
    h.out.clear();
    h.press('[');
    let (id, req) = h.asked(is_listing).expect("listed");
    let first = "c2".repeat(20);
    assert_eq!(
        req,
        FetchReq::Changes {
            worktree: at("/a"),
            scope: ChangeScope::Commits {
                first: first.clone(),
                last: first.clone(),
            },
            turns_of: None,
            ignore_whitespace: false,
        }
    );
    h.answer(id, FetchBody::Changes { changes: changes() });
    let screen = h.screen();
    assert!(screen.contains("Commit c2c2c2c"), "{screen}");
    assert!(
        screen.contains("Commit c2c2c2c · second change · Ada"),
        "{screen}"
    );
    // In the list, ⇧↓ takes in the older one too.
    h.key(KeyCode::BackTab, KeyModifiers::SHIFT);
    h.key(KeyCode::Down, KeyModifiers::SHIFT);
    let (id, req) = h.asked(is_listing).expect("listed");
    h.answer(id, FetchBody::Changes { changes: changes() });
    let FetchReq::Changes { scope, .. } = req else {
        unreachable!()
    };
    assert_eq!(
        scope,
        ChangeScope::Commits {
            first: "c1".repeat(20),
            last: first,
        }
    );
    // Esc goes back to everything.
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    h.reply(is_state, told(state()));
    let (_, req) = h.asked(is_listing).expect("listed");
    assert!(
        matches!(
            req,
            FetchReq::Changes {
                scope: ChangeScope::Branch {},
                ..
            }
        ),
        "{req:?}"
    );
}

#[test]
fn find_goes_to_the_lines_that_have_the_text() {
    // From the files: the keys go to the line found.
    let mut h = uncommitted();
    h.press('/');
    h.typed("new");
    let screen = h.screen();
    assert!(screen.contains("Find: new"), "{screen}");
    assert!(screen.contains("1 of 1"), "{screen}");
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    // The keys are on the line found: a comment goes on it.
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.typed("x");
    h.key(KeyCode::Enter, KeyModifiers::NONE);
    h.press('S');
    let Some((_, Action::Send { text, .. })) = h.acts.pop() else {
        panic!("not sent");
    };
    assert!(text.contains("src/main.rs:2\n> +    new();\nx\n"), "{text}");
}

#[test]
fn asking_to_commit_sends_the_gui_s_prompt() {
    let mut h = Harness::new();
    h.read(history(), changes(), &[]);
    h.press('c');
    let (_, action) = h.acts.pop().expect("asked");
    let Action::Send {
        session,
        text,
        mode,
        ..
    } = action
    else {
        panic!("{action:?}");
    };
    assert_eq!((session, mode), (sid(1), SendMode::Queue));
    assert_eq!(text, rampant_view::changes::acting::COMMIT_PROMPT);
    assert_eq!(h.message().as_deref(), Some("Asked Claude Code to commit"));
}

#[test]
fn file_mode_shows_the_file_whole_with_its_changes_marked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/main.rs"),
        "fn main() {\n    new();\n}\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> b\n",
    )
    .unwrap();
    let mut h = Harness::with(&path, SessionStatus::Idle {});
    let changes = Changes {
        files: vec![file("src/main.rs", 'M', (1, 1))],
        ..Changes::default()
    };
    h.read(history(), changes, &[("src/main.rs", main_patch())]);
    h.press('o');
    let screen = h.screen();
    assert!(screen.contains("src/main.rs  whole"), "{screen}");
    let line = (screen.lines()).find(|l| l.contains("new();")).unwrap();
    assert!(line.contains("▌  2     new();"), "{screen}");
    assert!(screen.contains("<<<<<<< HEAD"), "{screen}");
    // `o` goes back to the diff.
    h.press('o');
    assert!(h.screen().contains("+     new();"), "{}", h.screen());
}

#[test]
fn a_markdown_file_shows_rendered_and_its_source_by_r() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    std::fs::write(
        dir.path().join("README.md"),
        "# Title\n\nSome **bold** text.\n\n- one\n- two\n",
    )
    .unwrap();
    let mut h = Harness::with(&path, SessionStatus::Idle {});
    let changes = Changes {
        files: vec![file("README.md", 'A', (6, 0))],
        ..Changes::default()
    };
    let readme = hunks(vec![hunk(0, 1, &["+# Title", "+", "+Some **bold** text."])]);
    h.read(history(), changes, &[("README.md", readme)]);
    h.press('o');
    let screen = h.screen();
    assert!(screen.contains("· r source"), "{screen}");
    // Rendered: no markers, the list's bullets.
    assert!(screen.contains("Some bold text."), "{screen}");
    assert!(screen.contains("• one"), "{screen}");
    assert!(!screen.contains("# Title"), "{screen}");
    // Its source, numbered, at the same part of it.
    h.press('r');
    let screen = h.screen();
    assert!(screen.contains("# Title"), "{screen}");
    assert!(screen.contains("Some **bold** text."), "{screen}");
    assert!(screen.contains("r rendered"), "{screen}");
    // The choice holds for the file when it is opened again.
    h.press('o');
    h.press('o');
    assert!(h.screen().contains("Some **bold** text."), "{}", h.screen());
    h.press('r');
    assert!(h.screen().contains("• two"), "{}", h.screen());
}

#[path = "tests_shown.rs"]
mod shown;

#[path = "tests_side.rs"]
mod side;

#[path = "tests_tray.rs"]
mod tray;
