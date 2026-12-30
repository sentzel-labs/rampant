//! What Rampant's processes use: [`rampant_view::resources`]'s formats and
//! readings of rampantd's `Jobs` topic, with the latest snapshot of each
//! machine kept for what reads it only when it shows.

pub mod view;

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, Global};
use rampant_protocol::JobsSnapshot;
pub use rampant_view::resources::*;

use crate::hosts::HostId;
use crate::sidebar::SidebarModel;

/// The latest snapshot, and the index to name what it lists by, for
/// what reads them only when it shows: a tooltip, or a menu.
#[derive(Clone, Default)]
pub struct Latest {
    pub jobs: Option<Rc<JobsSnapshot>>,
    pub memory: Memory,
    pub model: Rc<SidebarModel>,
}

/// Per-host cache of [`Latest`] snapshots so multiple daemons never
/// overwrite each other's jobs or process metadata.
#[derive(Default)]
struct LatestByHost(HashMap<HostId, Latest>);

impl Global for LatestByHost {}

impl Latest {
    /// Stores `latest` for `host`.
    pub fn set_for_host(host: &HostId, latest: Latest, cx: &mut App) {
        if !cx.has_global::<LatestByHost>() {
            cx.set_global(LatestByHost::default());
        }
        cx.global_mut::<LatestByHost>()
            .0
            .insert(host.clone(), latest);
    }

    pub fn remove_host(host: &HostId, cx: &mut App) {
        if cx.has_global::<LatestByHost>() {
            cx.global_mut::<LatestByHost>().0.remove(host);
        }
    }

    pub fn for_host<'a>(host: &HostId, cx: &'a App) -> Option<&'a Latest> {
        cx.try_global::<LatestByHost>()
            .and_then(|map| map.0.get(host))
    }

    pub fn memory_for(host: &HostId, cx: &App) -> Memory {
        Self::for_host(host, cx)
            .map(|l| l.memory)
            .unwrap_or_default()
    }

    pub fn get_for(host: &HostId, cx: &App) -> Option<Rc<JobsSnapshot>> {
        Self::for_host(host, cx).and_then(|l| l.jobs.clone())
    }

    pub fn get(cx: &App) -> Option<Rc<JobsSnapshot>> {
        Self::get_for(&HostId::Local, cx)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rampant_protocol::{JobOwner, JobRole};

    use crate::sidebar::model::AgentRow;
    pub(crate) use rampant_view::resources::fixtures::{job, snapshot};

    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn only_quiet_idle_agents_are_offered_to_stop() {
        use crate::sidebar::menu::tests::row;
        use rampant_protocol::SessionStatus;
        let idle = row(SessionStatus::Idle {});
        let s = snapshot(
            vec![job(
                JobOwner::Agent { session: idle.id },
                JobRole::Runtime {},
                1,
                300 * MB,
            )],
            None,
        );
        assert_eq!(stop_blocker(&idle, Some(&s)), None);
        assert_eq!(idle_agents([&idle], &s), (vec![(idle.id, None)], 300 * MB));
        let working = AgentRow {
            status: SessionStatus::Working {},
            ..idle.clone()
        };
        assert_eq!(
            stop_blocker(&working, Some(&s)).as_deref(),
            Some("mid-turn")
        );
        let needs = AgentRow {
            needs_you: true,
            ..idle.clone()
        };
        assert_eq!(idle_agents([&needs], &s).0, Vec::new());
        let mut with_cmd = s.clone();
        let mut cmd = job(
            JobOwner::Agent { session: idle.id },
            JobRole::Command {},
            2,
            MB,
        );
        cmd.command = "npm test".into();
        with_cmd.jobs.push(cmd);
        assert_eq!(
            stop_blocker(&idle, Some(&with_cmd)).as_deref(),
            Some("npm test is running")
        );
        assert_eq!(idle_agents([&idle], &with_cmd).0, Vec::new());
        // A command's paths name their files, and a long one is cut.
        with_cmd.jobs.last_mut().unwrap().command =
            "/opt/node/bin/node /Users/someone/code/tool/packages/mcp/dist/index.js --port 4000 --verbose"
                .into();
        assert_eq!(
            stop_blocker(&idle, Some(&with_cmd)).as_deref(),
            Some("node index.js … is running")
        );
        let background = AgentRow {
            background: Some("cd /tmp/x &&\n  npm run dev".into()),
            ..idle.clone()
        };
        assert_eq!(
            stop_blocker(&background, None).as_deref(),
            Some("cd x && npm run … is running")
        );
        with_cmd
            .jobs
            .push(job(JobOwner::Stray {}, JobRole::Stray {}, 9, 900 * MB));
        with_cmd.daemon_footprint = Some(42 * MB);
        let summary = Memory::of(&with_cmd, Some(168 * MB)).summary();
        assert_eq!(summary.app.as_deref(), Some("168 MB"));
        assert_eq!(summary.daemon, "42 MB");
        assert_eq!(summary.work, "301 MB");
        assert_eq!(summary.total, "511 MB");
        assert_eq!(
            Memory::of(&with_cmd, Some(168 * MB))
                .status(HostId::Local, None)
                .total,
            summary.total
        );
    }
}
