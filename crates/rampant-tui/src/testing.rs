//! Rows, configs and events for the unit tests.

use rampant_client::{ConnState, Event, TopicHandle, WorkspaceView};
use rampant_model::{RunSeq, SessionId, TerminalId};
use rampant_protocol::{
    AppConfig, DaemonPhase, DaemonRow, ProjectId, ProjectRow, Row, ServerMsg, SessionStatus,
    SessionSummary, SubId, TerminalKind, TerminalLifecycle, TerminalRow, TopicSnapshot,
    WorktreeRef, WorktreeRow,
};

pub fn sid(n: u8) -> SessionId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T0{n:02}").parse().unwrap()
}

pub fn tid(n: u8) -> TerminalId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T1{n:02}").parse().unwrap()
}

pub fn project(id: &str, name: &str) -> Row {
    Row::Project(ProjectRow {
        former: Vec::new(),
        worktrees_unread: false,
        muted: false,
        env_hint_hidden: false,
        images_unread: false,
        profile: None,
        id: ProjectId(id.into()),
        name: name.into(),
        renamed: None,
        root: format!("/{name}"),
        common_git_dir: None,
        kind: Default::default(),
        last_harness: None,
        icon: None,
        images: Vec::new(),
        github: None,
    })
}

pub fn worktree(project: &str, path: &str, branch: Option<&str>, main: bool) -> Row {
    Row::Worktree(WorktreeRow {
        project: ProjectId(project.into()),
        path: path.into(),
        branch: branch.map(Into::into),
        head: None,
        main,
        base: None,
        locked: false,
        prunable: false,
        diff: None,
        uncommitted: None,
        commits: 0,
        committed_ms: None,
        created_ms: None,
        pr: None,
        issue: None,
        upstream: None,
    })
}

/// Session `n` titled `title`, in `at` (project and worktree path) if
/// given.
pub fn session(n: u8, at: Option<(&str, &str)>, title: &str, status: SessionStatus) -> Row {
    Row::Session(SessionSummary {
        parent: None,
        side_chat_of: None,
        profile: String::new(),
        harness: rampant_model::Harness::Claude,
        approvals: Default::default(),
        model: None,
        mode: None,
        effort: None,
        defaults: None,
        run_approvals: None,
        id: sid(n),
        cwd: at.map_or("/elsewhere", |(_, p)| p).into(),
        project: at.map(|(p, _)| ProjectId(p.into())),
        worktree: at.map(|(p, path)| WorktreeRef {
            project: ProjectId(p.into()),
            path: path.into(),
        }),
        title: Some(title.into()),
        status,
        clock: None,
        effective_attention: None,
        disposition: None,
        stop: None,
        usage_limit: None,
        unseen: false,
        completed: false,
        last_turn_failed: false,
        draft_preview: None,
        queued: 0,
        armed: None,
        unprompted: false,
        background: None,
        subagents: Vec::new(),
        open_request: None,
        open_request_ids: Vec::new(),
        created_ms: i64::from(n),
        last_activity_ms: 0,
    })
}

pub fn shell(n: u8, project: &str, path: &str, foreground: &str) -> Row {
    Row::Terminal(TerminalRow {
        id: tid(n),
        worktree: WorktreeRef {
            project: ProjectId(project.into()),
            path: path.into(),
        },
        kind: TerminalKind::Shell,
        profile: None,
        run: RunSeq(1),
        lifecycle: TerminalLifecycle::Running {},
        title: None,
        cwd: None,
        foreground: Some(foreground.into()),
        created_ms: i64::from(n),
        last_activity_ms: 0,
        bell_seq: 0,
        last_command: None,
        command: None,
    })
}

pub fn workspace(order: &[&str]) -> WorkspaceView {
    WorkspaceView {
        sidebar_projects: order.iter().map(|p| ProjectId((*p).into())).collect(),
        ..Default::default()
    }
}

pub fn app_config() -> AppConfig {
    AppConfig {
        custom_themes: Vec::new(),
        path: "/tmp/config.yaml".to_owned(),
        editor: Default::default(),
        theme: Default::default(),
        light_theme: rampant_model::config::DEFAULT_LIGHT_THEME,
        dark_theme: rampant_model::config::DEFAULT_DARK_THEME,
        text_size: 14,
        cursor_blink: false,
        option_as_meta: false,
        copy_on_select: true,
        padding_color: Default::default(),
        status_bar: Default::default(),
        usage_meters: Default::default(),
        project_icons: true,
        project_icon_size: 16,
        spinner: Default::default(),
        spinner_color: Default::default(),
        inactive_pane_opacity: 1.,
        ghostty: None,
        terminal_font: Default::default(),
        interaction: Box::default(),
        idle_stop_secs: None,
        outside_processes: Default::default(),
        github_issue_actions: Default::default(),
        github_pr_actions: Default::default(),
        sidebar_sort: Default::default(),
        hide_project_chevrons: false,
        banners: Default::default(),
        notification_sounds: Default::default(),
        default_modes: Default::default(),
        hide_older_codex_models: false,
        hide_older_claude_models: false,
        agent_order: None,
        diagnostics: Vec::new(),
        settings: Vec::new(),
    }
}

pub fn daemon_row() -> Row {
    Row::Daemon(DaemonRow {
        profiles: Vec::new(),
        phase: DaemonPhase::Ready {},
        harnesses: Vec::new(),
        usage: Vec::new(),
        plugin_problem: None,
        disk_full: false,
    })
}

/// The events of a connection that is welcomed and gets the snapshots of
/// the `Index`, under `index`, with `rows`, and of the `Workspace`, under
/// `workspace`, listing `order`.
pub fn connect(
    index: TopicHandle,
    workspace: TopicHandle,
    rows: Vec<Row>,
    order: &[&str],
    config: Option<AppConfig>,
) -> Vec<Event> {
    connect_with(index, workspace, rows, order, config, Vec::new())
}

/// [`connect`] with the `Workspace`'s rows: its layouts and selection.
pub fn connect_with(
    index: TopicHandle,
    workspace: TopicHandle,
    rows: Vec<Row>,
    order: &[&str],
    config: Option<AppConfig>,
    workspace_rows: Vec<Row>,
) -> Vec<Event> {
    let mut rows = rows;
    // A test's own daemon row says which agents can run.
    if !rows.iter().any(|r| matches!(r, Row::Daemon(_))) {
        rows.push(daemon_row());
    }
    vec![
        Event::State(ConnState::Connecting),
        Event::State(ConnState::Negotiating),
        Event::Welcome {
            instance: "01JEB6Q8Z3M4N5P6Q7R8S9T0VW".parse().unwrap(),
            build_id: "b".into(),
            build_seq: 1,
            projection_epoch: 1,
            phase: DaemonPhase::Ready {},
            store_id: String::new(),
        },
        Event::State(ConnState::Synchronizing),
        Event::Resubscribed {
            handle: index,
            sub: SubId(1),
        },
        Event::Resubscribed {
            handle: workspace,
            sub: SubId(2),
        },
        Event::Topic {
            handle: index,
            msg: ServerMsg::Snapshot {
                sub: SubId(1),
                seq: 0,
                body: TopicSnapshot::Index { rows },
            },
        },
        Event::Topic {
            handle: workspace,
            msg: ServerMsg::Snapshot {
                sub: SubId(2),
                seq: 0,
                body: TopicSnapshot::Workspace {
                    ui_state: None,
                    display: None,
                    config: config.map(Box::new),
                    profile: None,
                    sidebar_projects: order.iter().map(|p| ProjectId((*p).into())).collect(),
                    rows: workspace_rows,
                },
            },
        },
        Event::State(ConnState::Ready),
        Event::DaemonReady,
    ]
}

pub fn pid(n: u8) -> rampant_model::PaneId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T2{n:02}").parse().unwrap()
}

pub fn wid(n: u8) -> rampant_model::WindowId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T3{n:02}").parse().unwrap()
}

pub fn did(n: u8) -> rampant_model::DividerId {
    format!("01JEB6Q8Z3M4N5P6Q7R8S9T4{n:02}").parse().unwrap()
}

/// `worktree`'s layout: tab `wid(1)` with the agents `left` and `right`
/// side by side (or `left` alone), the right one selected; and the
/// selection of `worktree`.
pub fn layout_rows(project: &str, path: &str, left: u8, right: Option<u8>) -> Vec<Row> {
    use rampant_protocol::layout::{
        Axis, Binding, LayoutRev, Node, Ratio, Window, WorkspaceSelection, WorktreeLayout,
    };
    let at = WorktreeRef {
        project: ProjectId(project.into()),
        path: path.into(),
    };
    let agent = |n| Binding::Agent { session: sid(n) };
    let (root, selected) = match right {
        None => (Node::leaf(pid(left), agent(left)), pid(left)),
        Some(right) => (
            Node::Split {
                divider: did(1),
                axis: Axis::LeftRight,
                ratio: Ratio::HALF,
                first: Box::new(Node::leaf(pid(left), agent(left))),
                second: Box::new(Node::leaf(pid(right), agent(right))),
            },
            pid(right),
        ),
    };
    let mut layout = WorktreeLayout::new(at.clone(), LayoutRev(1));
    layout.windows.push(Window {
        id: wid(1),
        name: None,
        root,
        selected,
        zoomed: false,
    });
    layout.active = Some(wid(1));
    vec![
        Row::WorktreeLayout(layout),
        Row::WorkspaceSelection(WorkspaceSelection {
            rev: LayoutRev(1),
            worktree: Some(at),
        }),
    ]
}
