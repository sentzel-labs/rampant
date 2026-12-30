//! Jobs and snapshots for tests.

use rampant_protocol::{Job, JobOwner, JobRole, JobsSnapshot, MemoryPressure};

const MB: u64 = 1024 * 1024;

pub fn job(owner: JobOwner, role: JobRole, pid: i32, footprint: u64) -> Job {
    Job {
        owner,
        worktree: None,
        role,
        run: None,
        pid,
        start_us: 1,
        pgid: pid,
        command: format!("cmd{pid}"),
        procs: Vec::new(),
        cpu: Some(1.),
        cpu5: None,
        footprint,
        growing: false,
        runaway: None,
        dismissed: false,
        ports: Vec::new(),
    }
}

pub fn snapshot(jobs: Vec<Job>, pressure: Option<MemoryPressure>) -> JobsSnapshot {
    JobsSnapshot {
        daemon_footprint: None,
        sampled_at_ms: 0,
        host: rampant_protocol::Host {
            cpus: 8,
            memory: 16 * 1024 * MB,
            used: None,
            pressure,
        },
        jobs,
        removed: Vec::new(),
    }
}
