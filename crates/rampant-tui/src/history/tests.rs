//! History in the app, its fetches answered by hand: what it asks
//! rampantd as it opens, pages, searches and filters; the preview; the
//! row's menu, continuing, forking and deleting; the archived sessions'
//! transcript and their list to restore one.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_model::{ActionId, Harness as Agent, ToolKind};
use rampant_protocol::{
    ActResult, Action, Created, Disposition, FetchBody, FetchId, FetchReq, HistoryCursor,
    HistoryDeletion, HistoryHit, HistoryMessage, HistoryOrder, HistorySnippet, HistoryTool, Row,
    SessionStatus,
};

use crate::app::tests::connected;
use crate::app::{App, Effect};
use crate::event::Event;
use crate::pickers::project::now_ms;
use crate::sidebar::Item;
use crate::testing::{project, session, sid, worktree};

const W: u16 = 140;
const H: u16 = 32;

pub(crate) struct Harness {
    pub app: App,
    next: u32,
    /// The fetches sent and not answered, with their IDs.
    pub out: Vec<(FetchId, FetchReq)>,
    pub acts: Vec<(ActionId, Action)>,
    pub effects: Vec<Effect>,
}

pub(crate) fn hit(n: usize, ago_ms: i64) -> HistoryHit {
    HistoryHit {
        harness: Agent::Claude,
        native_id: format!("s{n}"),
        title: format!("past work {n}"),
        title_matches: Vec::new(),
        cwd: Some("/a".into()),
        last_ms: now_ms() - ago_ms,
        snippet: None,
        missing: Vec::new(),
        session: None,
        archived: None,
        path: format!("/logs/s{n}.jsonl"),
        profile: None,
        counts: None,
        resume_command: format!("claude --resume s{n}"),
        no_fork: None,
    }
}

fn message(id: i64, user: bool, text: &str) -> HistoryMessage {
    HistoryMessage {
        id,
        user,
        at_ms: now_ms(),
        text: text.into(),
        tool: None,
        notice: None,
    }
}

fn call(id: i64, command: &str) -> HistoryMessage {
    HistoryMessage {
        id,
        user: false,
        at_ms: now_ms(),
        text: String::new(),
        tool: Some(HistoryTool {
            tool: ToolKind::Bash,
            name: "Bash".into(),
            input: serde_json::json!({ "command": command }),
        }),
        notice: None,
    }
}

pub(crate) fn page(hits: Vec<HistoryHit>, more: bool) -> FetchBody {
    FetchBody::BrowseHistory {
        next: more.then_some(HistoryCursor {
            last_ms: 0,
            id: 1,
            mentioning: false,
            score: None,
        }),
        hits,
        indexing: false,
    }
}

fn rows_with(extra: Vec<Row>) -> Vec<Row> {
    let mut rows = vec![
        project("p1", "alpha"),
        worktree("p1", "/a", Some("main"), true),
        session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
    ];
    rows.extend(extra);
    rows
}

/// An archived session `n`, `title`.
pub(crate) fn archived(n: u8, title: &str) -> Row {
    let mut row = session(n, Some(("p1", "/a")), title, SessionStatus::Idle {});
    if let Row::Session(s) = &mut row {
        s.disposition = Some(Disposition::Archived {
            since_ms: now_ms() - 60_000,
        });
    }
    row
}

impl Harness {
    pub fn new(extra: Vec<Row>) -> Self {
        Self {
            app: connected(rows_with(extra)),
            next: 100,
            out: Vec::new(),
            acts: Vec::new(),
            effects: Vec::new(),
        }
    }

    /// History opened from the palette.
    pub fn history() -> Self {
        let mut h = Self::new(Vec::new());
        h.run("show-history");
        h
    }

    pub fn run(&mut self, name: &str) {
        let effects = crate::pickers::testing::run(&mut self.app, name);
        self.take(effects);
    }

    pub fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Fetch(req) => {
                    let id = FetchId(self.next);
                    self.next += 1;
                    self.app.fetch_sent(id, &req);
                    self.out.push((id, req));
                }
                Effect::Act { id, action } => self.acts.push((id, action)),
                other => self.effects.push(other),
            }
        }
    }

    pub fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let event = Event::Key(KeyEvent::new(code, modifiers));
        let effects = self.app.update(event, Instant::now());
        self.take(effects);
    }

    pub fn press(&mut self, code: KeyCode) {
        self.key(code, KeyModifiers::NONE);
    }

    pub fn ctrl(&mut self, c: char) {
        self.key(KeyCode::Char(c), KeyModifiers::CONTROL);
    }

    pub fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.press(KeyCode::Char(c));
        }
    }

    pub fn asked(&mut self, pick: impl Fn(&FetchReq) -> bool) -> Option<(FetchId, FetchReq)> {
        let at = self.out.iter().rposition(|(_, r)| pick(r))?;
        Some(self.out.remove(at))
    }

    pub fn answer(&mut self, id: FetchId, body: FetchBody) {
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

    /// Answers the latest fetch `pick` takes with `body`.
    pub fn reply(&mut self, pick: impl Fn(&FetchReq) -> bool, body: FetchBody) -> FetchReq {
        let (id, req) = (self.asked(pick)).unwrap_or_else(|| panic!("not asked: {:?}", self.out));
        self.answer(id, body);
        req
    }

    pub fn ack(&mut self, id: ActionId, result: ActResult) {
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

    pub fn screen(&self) -> String {
        crate::screen(&self.app, W, H)
    }

    pub fn message(&self) -> Option<String> {
        self.app.messages.current().map(|m| m.text.clone())
    }
}

fn browse(r: &FetchReq) -> bool {
    matches!(r, FetchReq::BrowseHistory { .. })
}

fn messages(r: &FetchReq) -> bool {
    matches!(r, FetchReq::HistoryMessages { .. })
}

fn done(created: Option<Created>) -> ActResult {
    ActResult::Done {
        created,
        draft_rev: None,
    }
}

#[test]
fn it_opens_from_the_palette_and_lists_the_first_page_by_day() {
    let mut h = Harness::history();
    assert_eq!(h.app.focus, crate::app::Focus::Main);
    let (id, req) = h.asked(browse).expect("asked");
    let FetchReq::BrowseHistory {
        query,
        after,
        limit,
        order,
        ..
    } = &req
    else {
        unreachable!()
    };
    assert_eq!(
        (query.as_str(), *after, *limit, *order),
        ("", None, super::PAGE, HistoryOrder::Newest)
    );
    let day = 86_400_000;
    h.answer(id, page(vec![hit(1, 60_000), hit(2, 3 * day)], false));
    let text = h.screen();
    assert!(text.contains("History"), "{text}");
    assert!(text.contains("Today"), "{text}");
    assert!(text.contains("past work 1"), "{text}");
    assert!(text.contains("past work 2"), "{text}");
    assert!(text.contains("2 sessions"), "{text}");
    // The first row's conversation is asked for.
    let (_, req) = h.asked(messages).expect("preview asked");
    assert!(
        matches!(req, FetchReq::HistoryMessages { native_id, before: None, .. } if native_id == "s1")
    );
}

#[test]
fn the_preview_folds_tool_calls_and_loads_earlier_messages_at_the_top() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    h.answer(id, page(vec![hit(1, 60_000)], false));
    h.reply(
        messages,
        FetchBody::HistoryMessages {
            messages: vec![
                message(10, true, "please fix the flaky test"),
                call(11, "cargo test"),
                call(12, "cargo test -p a"),
                message(13, false, "Fixed: the **timeout** was too short."),
            ],
            earlier: true,
        },
    );
    let text = h.screen();
    assert!(text.contains("please fix the flaky test"), "{text}");
    assert!(text.contains("2 tool calls · Bash"), "{text}");
    assert!(text.contains("Fixed: the timeout was too short."), "{text}");
    // Tab reads the preview; Home goes to the top and asks for more.
    h.press(KeyCode::Tab);
    h.press(KeyCode::Home);
    let (_, req) = h.asked(messages).expect("earlier asked");
    assert!(
        matches!(
            req,
            FetchReq::HistoryMessages {
                before: Some(10),
                ..
            }
        ),
        "{req:?}"
    );
}

#[test]
fn typing_searches_best_first_and_escape_clears_then_leaves() {
    let mut h = Harness::history();
    h.out.clear();
    h.typed("flaky");
    let (_, req) = h.asked(browse).expect("asked");
    assert!(
        matches!(&req, FetchReq::BrowseHistory { query, order: HistoryOrder::Best, .. } if query == "flaky"),
        "{req:?}"
    );
    h.press(KeyCode::Esc);
    let (_, req) = h.asked(browse).expect("asked again");
    assert!(matches!(&req, FetchReq::BrowseHistory { query, .. } if query.is_empty()));
    h.press(KeyCode::Esc);
    assert_eq!(h.app.focus, crate::app::Focus::Sidebar);
}

#[test]
fn the_next_page_is_asked_as_the_selection_nears_the_end() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    h.answer(id, page((0..20).map(|n| hit(n, 1000)).collect(), true));
    h.out.clear();
    for _ in 0..6 {
        h.press(KeyCode::Down);
    }
    let (_, req) = h.asked(browse).expect("next page");
    assert!(matches!(
        req,
        FetchReq::BrowseHistory { after: Some(_), .. }
    ));
}

#[test]
fn filters_step_from_their_menu_and_ask_again() {
    let mut h = Harness::history();
    h.out.clear();
    h.ctrl('t');
    let text = h.screen();
    assert!(text.contains("Filters"), "{text}");
    assert!(text.contains("‹ Any agent ›"), "{text}");
    // Agent: the first harness after "any".
    h.press(KeyCode::Right);
    let (_, req) = h.asked(browse).expect("asked");
    assert!(
        matches!(&req, FetchReq::BrowseHistory { filter, .. } if filter.harness == Some(Agent::ALL[0])),
        "{req:?}"
    );
    // Status: archived only.
    for _ in 0..4 {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Enter);
    let (_, req) = h.asked(browse).expect("asked");
    assert!(matches!(&req, FetchReq::BrowseHistory { filter, .. } if filter.archived));
    assert!(h.screen().contains("‹ Archived ›"));
    h.press(KeyCode::Esc);
    assert!(!h.screen().contains("Filters"));
}

#[test]
fn continuing_resumes_it_and_shows_the_new_session_at_the_message_found() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    let mut found = hit(1, 1000);
    let tmp = std::env::temp_dir().to_string_lossy().into_owned();
    found.cwd = Some(tmp.clone());
    found.snippet = Some(HistorySnippet {
        user: true,
        text: "the flaky test".into(),
        matches: vec![(4, 9)],
        message: Some(7),
        find: vec!["flaky".into()],
    });
    h.answer(id, page(vec![found], false));
    h.press(KeyCode::Enter);
    let (act, action) = h.acts.pop().expect("acted");
    assert!(
        matches!(&action, Action::NewSession { resume: Some(n), fork: false, cwd, .. } if n == "s1" && *cwd == tmp),
        "{action:?}"
    );
    h.ack(act, done(Some(Created::Session { session: sid(1) })));
    assert_eq!(h.app.opened, Some(Item::Session(sid(1))));
    // The chat asks where the message is.
    let (_, req) = h
        .asked(|r| matches!(r, FetchReq::FindMessage { .. }))
        .expect("found asked");
    assert!(
        matches!(&req, FetchReq::FindMessage { session, message: 7, native_id, .. } if *session == sid(1) && native_id == "s1"),
        "{req:?}"
    );
}

#[test]
fn the_row_menu_forks_copies_and_opens_an_archived_transcript() {
    let mut h = Harness::new(vec![archived(5, "old archived work")]);
    h.run("show-history");
    let (id, _) = h.asked(browse).unwrap();
    let mut a = hit(1, 1000);
    a.archived = Some(sid(5));
    a.cwd = Some(std::env::temp_dir().to_string_lossy().into_owned());
    h.answer(id, page(vec![a], false));
    h.ctrl('o');
    let text = h.screen();
    for label in [
        "Continue",
        "Fork",
        "Read the transcript",
        "Copy session ID",
        "Move to Trash…",
    ] {
        assert!(text.contains(label), "{label}: {text}");
    }
    // Copy session ID: past Fork, Read, Copy session link (Open worktree
    // is off, its directory not listed).
    for _ in 0..4 {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Enter);
    assert!(
        h.effects
            .iter()
            .any(|e| matches!(e, Effect::Copy(t) if t == "s1")),
        "{:?}",
        h.effects
    );
    h.ctrl('o');
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let (_, action) = h.acts.pop().expect("forked");
    assert!(
        matches!(action, Action::NewSession { fork: true, .. }),
        "{action:?}"
    );
    h.ctrl('o');
    h.press(KeyCode::Down);
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let text = h.screen();
    assert!(text.contains("old archived work"), "{text}");
    assert!(text.contains("Archived · read-only"), "{text}");
}

#[test]
fn a_session_that_cant_fork_says_why() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    let mut one = hit(1, 1000);
    one.no_fork = Some("it is still running".into());
    h.answer(id, page(vec![one], false));
    h.ctrl('o');
    assert!(h.screen().contains("it is still running"));
}

#[test]
fn deleting_asks_what_it_would_do_then_moves_it_to_the_trash() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    h.answer(id, page(vec![hit(1, 1000), hit(2, 2000)], false));
    h.ctrl('x');
    let (id, req) = h
        .asked(|r| matches!(r, FetchReq::HistoryDeletion { .. }))
        .expect("asked");
    assert!(matches!(req, FetchReq::HistoryDeletion { native_id, .. } if native_id == "s1"));
    h.answer(
        id,
        FetchBody::HistoryDeletion {
            deletion: HistoryDeletion {
                paths: vec!["/logs/s1.jsonl".into()],
                archived: 1,
                refused: None,
            },
        },
    );
    let text = h.screen();
    assert!(
        text.contains("Moves 1 file to the Trash and deletes the archived session"),
        "{text}"
    );
    h.press(KeyCode::Enter);
    let (act, action) = h.acts.pop().expect("deleted");
    assert!(
        matches!(&action, Action::DeleteHistory { native_id, archived: 1, paths, .. } if native_id == "s1" && paths.len() == 1),
        "{action:?}"
    );
    h.ack(act, done(None));
    let text = h.screen();
    assert!(!text.contains("past work 1"), "{text}");
    assert!(text.contains("past work 2"), "{text}");
    assert_eq!(h.message().as_deref(), Some("Moved to the Trash"));
}

#[test]
fn a_session_rampant_runs_isnt_deleted_from_here() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    let mut live = hit(1, 1000);
    live.session = Some(sid(1));
    h.answer(id, page(vec![live], false));
    h.ctrl('x');
    assert!(
        h.asked(|r| matches!(r, FetchReq::HistoryDeletion { .. }))
            .is_none()
    );
    assert_eq!(
        h.message().as_deref(),
        Some("It can't be deleted here: open in Rampant")
    );
    // Enter shows it.
    h.press(KeyCode::Enter);
    assert_eq!(h.app.opened, Some(Item::Session(sid(1))));
}

#[test]
fn restore_lists_the_archived_sessions_and_restores_one() {
    let mut h = Harness::new(vec![
        archived(5, "old archived work"),
        archived(6, "older one"),
    ]);
    h.run("restore-session");
    let text = h.screen();
    assert!(text.contains("old archived work"), "{text}");
    assert!(text.contains("older one"), "{text}");
    assert!(text.contains("2 archived sessions"), "{text}");
    assert!(
        text.contains("Every archived session in History…"),
        "{text}"
    );
    h.typed("older");
    h.press(KeyCode::Enter);
    let (act, action) = h.acts.pop().expect("restored");
    assert_eq!(action, Action::Restore { session: sid(6) });
    h.ack(act, done(None));
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.opened, Some(Item::Session(sid(6))));
}

#[test]
fn the_archive_reads_a_transcript_and_restores_it() {
    let mut h = Harness::new(vec![archived(5, "old archived work")]);
    h.run("restore-session");
    h.ctrl('o');
    let text = h.screen();
    assert!(text.contains("old archived work"), "{text}");
    assert!(
        text.contains("Archived · read-only · ⌃R restores"),
        "{text}"
    );
    h.ctrl('r');
    let (act, action) = h.acts.pop().expect("restored");
    assert_eq!(action, Action::Restore { session: sid(5) });
    h.ack(act, done(None));
    assert_eq!(h.app.opened, Some(Item::Session(sid(5))));
}

#[test]
fn every_archived_session_opens_history_on_the_archive() {
    let mut h = Harness::new(vec![archived(5, "old archived work")]);
    h.run("restore-session");
    h.press(KeyCode::Up);
    h.press(KeyCode::End);
    for _ in 0..3 {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Enter);
    let (_, req) = h.asked(browse).expect("history asked");
    assert!(
        matches!(&req, FetchReq::BrowseHistory { filter, .. } if filter.archived),
        "{req:?}"
    );
}

#[test]
fn a_session_link_to_an_archived_session_opens_its_transcript() {
    let h = Harness::new(vec![archived(5, "old archived work")]);
    let parts = crate::pickers::testing::Parts {
        sidebar: h.app.sidebar.model.clone(),
        ..Default::default()
    };
    let ctx = parts.ctx();
    let link = crate::diagnostics::debug_info::session_link(None, sid(5));
    let Some(Ok(uis)) = super::archive::session_link(&ctx, &link) else {
        panic!("not a session link");
    };
    assert!(matches!(
        uis[..],
        [crate::views::Ui::Open(_), crate::views::Ui::FocusMain]
    ));
    let live = crate::diagnostics::debug_info::session_link(None, sid(1));
    let Some(Ok(uis)) = super::archive::session_link(&ctx, &live) else {
        panic!("not a session link");
    };
    assert!(matches!(uis[..], [crate::views::Ui::Select(Item::Session(s))] if s == sid(1)));
    assert!(super::archive::session_link(&ctx, "https://example.com").is_none());
}

#[test]
fn calls_line_names_the_tools_once() {
    let calls = [call(1, "a"), call(2, "b")];
    assert_eq!(
        super::preview::calls_line(&calls, &[]),
        "2 tool calls · Bash"
    );
    assert_eq!(super::preview::calls_line(&calls[..1], &[]), "Bash · a");
}

#[test]
fn it_lists_the_profile_shown_s_sessions_until_told_every_profile_s() {
    let mut parts = crate::pickers::testing::Parts::default();
    let profile = |id: &str| rampant_protocol::ProfileRow {
        id: id.into(),
        label: id.into(),
        color: "#3366cc".into(),
        roots: Vec::new(),
        default: false,
        harnesses: Vec::new(),
    };
    parts.sidebar.profiles = vec![profile("home"), profile("work")];
    let ctx = parts.ctx();
    use super::{FilterAct, HistoryView};
    let mut view = HistoryView::new(Some("home".into()));
    let menu = view.filters_menu(&ctx);
    let entry = (menu.entries.iter()).find(|e| e.act == FilterAct::Profiles);
    assert_eq!(entry.and_then(|e| e.value.as_deref()), Some("This one's"));
    assert_eq!(
        view.question(&ctx, 0).unwrap().filter.profile.as_deref(),
        Some("home")
    );
    assert!(view.step_filter(&ctx, FilterAct::Profiles, 1));
    assert_eq!(view.question(&ctx, 0).unwrap().filter.profile, None);
    assert!(view.step_filter(&ctx, FilterAct::Profiles, 1));
    assert_eq!(
        view.question(&ctx, 0).unwrap().filter.profile.as_deref(),
        Some("home")
    );
    // One profile has nothing to toggle.
    parts.sidebar.profiles.truncate(1);
    let ctx = parts.ctx();
    let menu = view.filters_menu(&ctx);
    assert!(!(menu.entries.iter()).any(|e| e.act == FilterAct::Profiles));
}

#[test]
fn a_session_whose_directory_is_gone_offers_its_snapshots_or_another_worktree() {
    let mut h = Harness::history();
    let (id, _) = h.asked(browse).unwrap();
    let mut gone = hit(1, 1000);
    gone.harness = Agent::Codex;
    let dir = tempfile::tempdir().unwrap();
    gone.cwd = Some(dir.path().join("gone").to_string_lossy().into_owned());
    h.answer(id, page(vec![gone], false));
    h.press(KeyCode::Enter);
    assert!(h.acts.is_empty(), "{:?}", h.acts);
    let screen = h.screen();
    assert!(screen.contains("Working directory unavailable"), "{screen}");
    assert!(screen.contains("Find snapshots in alpha…"), "{screen}");
    assert!(screen.contains("Continue in alpha › main"), "{screen}");
    // Continuing it in another worktree resumes it there.
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let (act, action) = h.acts.pop().expect("resumed");
    assert!(
        matches!(&action, Action::NewSession { resume: Some(n), cwd, .. } if n == "s1" && cwd == "/a"),
        "{action:?}"
    );
    h.ack(act, done(None));
    // Its snapshots are looked for among the project's removed worktrees.
    h.press(KeyCode::Enter);
    h.press(KeyCode::Enter);
    let screen = h.screen();
    assert!(screen.contains("alpha"), "{screen}");
    let removed = (h.out.iter()).any(|(_, r)| matches!(r, FetchReq::RemovedWorktrees { .. }));
    assert!(removed, "{:?}", h.out);
}
