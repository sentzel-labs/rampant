//! Why a worktree's device waits in rampantd's queue, as the desktop app's
//! device pane says it: what it waits for, what would make it go on, and
//! the devices of other worktrees whose closing makes room ("Close that
//! device").

use rampant_protocol::{
    DeviceBaseState, DeviceControl, DevicePhase, DeviceRow, DeviceWait, DevicesSnapshot,
    WorktreeRef,
};

/// What a waiting device's card says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wait {
    pub title: String,
    pub hint: Option<String>,
    /// When it is tried again by itself, for an outage.
    pub until_ms: Option<i64>,
    /// It is about to start rather than waiting.
    pub starting: bool,
    /// The devices of other worktrees to close to make room, each with its
    /// worktree's name where there are several to tell apart.
    pub closers: Vec<Closer>,
}

/// Another worktree's device that can be closed to make room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closer {
    pub worktree: WorktreeRef,
    pub name: Option<String>,
}

impl Closer {
    /// What its button says.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("Close {name}'s device"),
            None => "Close that device".to_owned(),
        }
    }
}

impl Wait {
    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            hint: None,
            until_ms: None,
            starting: false,
            closers: Vec::new(),
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    fn closing(mut self, others: &Others) -> Self {
        self.closers = others.closers();
        self
    }
}

/// The memory a device is expected to take.
fn size(bytes: Option<u64>) -> Option<String> {
    Some(format!(
        "about {:.1} GB",
        bytes? as f64 / (1u64 << 30) as f64
    ))
}

/// Why `row`, `position` in the queue, waits for `wait`; `name` names a
/// worktree.
pub fn queued(
    all: &DevicesSnapshot,
    row: &DeviceRow,
    position: u32,
    wait: &DeviceWait,
    name: &dyn Fn(&WorktreeRef) -> String,
) -> Wait {
    let pool = &all.pool;
    let outage = all.outage.as_ref().filter(|o| !o.over);
    let wait = match wait {
        DeviceWait::Outage { retry_ms } => Wait {
            until_ms: Some(*retry_ms),
            ..Wait::new("All simulators stopped").hint(
                "The Mac's simulator service failed. The device starts again by itself, with its apps.",
            )
        },
        DeviceWait::Slot {} if outage.is_some() => Wait::new("Waiting for another device to start")
            .hint("All simulators stopped. They are started again one at a time."),
        // rampantd gives this reason too while the next is about to start.
        DeviceWait::Slot {}
            if position == 1
                && pool.booted < pool.limit
                && pool.booted + pool.elsewhere < pool.total =>
        {
            Wait {
                starting: true,
                ..Wait::new(format!("Starting {}", row.model)).hint("Still about to start")
            }
        }
        DeviceWait::Slot {} => slot(all, &row.worktree, name),
        DeviceWait::Elsewhere {} => {
            let own = Others::of(all, &row.worktree, name);
            let too = own.makes_room();
            let hint = match pool.elsewhere {
                1 => format!(
                    "Rampant keeps to {} running simulators on the Mac, and one of them isn't its own. Shut that one down to go on.{too}",
                    pool.total
                ),
                n => format!(
                    "Rampant keeps to {} running simulators on the Mac, and {n} that aren't its own are running. Shut one of those down to go on.{too}",
                    pool.total
                ),
            };
            Wait::new("Waiting for a simulator outside Rampant")
                .hint(hint)
                .closing(&own)
        }
        DeviceWait::Memory {} => {
            let takes = size(pool.next_bytes).map(|size| format!(", and a device takes {size}"));
            let own = Others::of(all, &row.worktree, name);
            Wait::new("Waiting for free memory")
                .hint(format!(
                    "The Mac is short of memory{}. It starts once other apps give some back.{}",
                    takes.unwrap_or_default(),
                    own.makes_room()
                ))
                .closing(&own)
        }
    };
    match position {
        0 | 1 => wait,
        n => {
            let ahead = match n - 1 {
                1 => "One other is ahead in the queue.".to_owned(),
                n => format!("{n} others are ahead in the queue."),
            };
            let hint = wait.hint.clone().unwrap_or_default();
            wait.hint(format!("{hint} {ahead}").trim().to_owned())
        }
    }
}

/// The devices of other worktrees that take a place.
struct Others<'a> {
    rows: Vec<&'a DeviceRow>,
    name: &'a dyn Fn(&WorktreeRef) -> String,
}

impl<'a> Others<'a> {
    fn of(
        all: &'a DevicesSnapshot,
        worktree: &WorktreeRef,
        name: &'a dyn Fn(&WorktreeRef) -> String,
    ) -> Self {
        let rows = (all.devices.iter())
            .filter(|d| d.worktree.path != worktree.path)
            .filter(|d| !matches!(d.phase, DevicePhase::Off {} | DevicePhase::Queued { .. }))
            .collect();
        Self { rows, name }
    }

    /// Those that can be closed, and aren't closing already.
    fn open(&self) -> Vec<&'a DeviceRow> {
        (self.rows.iter())
            .filter(|d| !matches!(d.phase, DevicePhase::Stopping {}))
            .copied()
            .collect()
    }

    /// One for each that can close. They have names only where that tells
    /// them apart.
    fn closers(&self) -> Vec<Closer> {
        let several = self.rows.len() > 1;
        (self.open().iter())
            .map(|d| Closer {
                worktree: d.worktree.clone(),
                name: several.then(|| (self.name)(&d.worktree)),
            })
            .collect()
    }

    /// How a hint goes on that tells of another way.
    fn makes_room(&self) -> String {
        match self.open().as_slice() {
            [] => String::new(),
            [one] => format!(
                " Closing the device for {}{} makes room too.",
                (self.name)(&one.worktree),
                match is_agents(one) {
                    true => ", which an agent is using,",
                    false => "",
                }
            ),
            _ => " Closing one of Rampant's makes room too.".to_owned(),
        }
    }
}

/// Whether an agent has control of the device.
pub fn is_agents(row: &DeviceRow) -> bool {
    let control = row.run.as_ref().and_then(|run| run.control.as_ref());
    matches!(control, Some(DeviceControl::Agent { .. }))
}

/// `names` in a sentence.
fn listed(names: &[String]) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => names.concat(),
    }
}

/// The card of one that waits for another of Rampant's.
fn slot(
    all: &DevicesSnapshot,
    worktree: &WorktreeRef,
    name: &dyn Fn(&WorktreeRef) -> String,
) -> Wait {
    let wait = Wait::new("Waiting for another device to close");
    let others = Others::of(all, worktree, name);
    let rule = match all.pool.limit {
        1 => "Rampant runs one device at a time".to_owned(),
        n => format!("Rampant runs {n} devices at a time"),
    };
    let names =
        |rows: &[&DeviceRow]| -> Vec<String> { rows.iter().map(|d| name(&d.worktree)).collect() };
    let closing = |d: &&&DeviceRow| matches!(d.phase, DevicePhase::Stopping {});
    if let Some(one) = others.rows.iter().find(closing) {
        return wait
            .hint(format!(
                "The one for {} is shutting down.",
                name(&one.worktree)
            ))
            .closing(&others);
    }
    let wait = match others.rows.as_slice() {
        [] => {
            let preparing = |b: &&rampant_protocol::DeviceBaseRow| {
                matches!(b.state, DeviceBaseState::Preparing { .. })
            };
            match all.bases.iter().find(preparing) {
                Some(base) => Wait::new(format!("Waiting while {} is prepared", base.model))
                    .hint("That is done once for each kind, and takes a minute or more."),
                // What takes the place is on nobody's list any more: it was
                // deleted, mostly for this one.
                None => Wait::new("Waiting for the old device to close")
                    .hint("It is shutting down, which takes a few seconds."),
            }
        }
        [one] => {
            let by = match is_agents(one) {
                true => " An agent is using it.",
                false => "",
            };
            let whose = name(&one.worktree);
            wait.hint(format!("{rule}, and the one for {whose} is running.{by}"))
        }
        several => {
            let used: Vec<_> = (several.iter().copied()).filter(|d| is_agents(d)).collect();
            let by = match used.as_slice() {
                [] => String::new(),
                used if used.len() == several.len() => " Agents are using them.".to_owned(),
                used => format!(" An agent is using the one for {}.", listed(&names(used))),
            };
            wait.hint(format!(
                "{rule}, and those for {} are.{by}",
                listed(&names(several))
            ))
        }
    };
    wait.closing(&others)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(devices: serde_json::Value) -> DevicesSnapshot {
        serde_json::from_value(serde_json::json!({
            "enabled": true,
            "pool": {"limit": 1, "total": 2, "booted": 1, "elsewhere": 0, "next_bytes": 3221225472u64},
            "devices": devices,
        }))
        .unwrap()
    }

    fn device(path: &str, phase: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": path,
            "worktree": {"project": "p1", "path": path},
            "model": "iPhone 17",
            "system": "iOS 27.3",
            "phase": phase,
        })
    }

    fn name(w: &WorktreeRef) -> String {
        w.path.trim_start_matches('/').to_owned()
    }

    #[test]
    fn waiting_for_another_device_offers_to_close_it() {
        let all = snapshot(serde_json::json!([
            device(
                "/a",
                serde_json::json!({"Queued": {"position": 2, "wait": {"Slot": {}}}})
            ),
            device("/b", serde_json::json!({"Ready": {}})),
        ]));
        let row = &all.devices[0];
        let wait = queued(&all, row, 2, &DeviceWait::Slot {}, &name);
        assert_eq!(wait.title, "Waiting for another device to close");
        assert_eq!(
            wait.hint.as_deref(),
            Some(
                "Rampant runs one device at a time, and the one for b is running. One other is ahead in the queue."
            )
        );
        assert_eq!(wait.closers.len(), 1);
        assert_eq!(wait.closers[0].label(), "Close that device");
        assert_eq!(wait.closers[0].worktree.path, "/b");
    }

    #[test]
    fn waiting_for_memory_names_the_devices_when_there_are_several() {
        let all = snapshot(serde_json::json!([
            device(
                "/a",
                serde_json::json!({"Queued": {"position": 1, "wait": {"Memory": {}}}})
            ),
            device("/b", serde_json::json!({"Ready": {}})),
            device("/c", serde_json::json!({"Ready": {}})),
        ]));
        let wait = queued(&all, &all.devices[0], 1, &DeviceWait::Memory {}, &name);
        assert_eq!(wait.title, "Waiting for free memory");
        let hint = wait.hint.unwrap();
        assert!(hint.contains("a device takes about 3.0 GB"), "{hint}");
        assert!(
            hint.ends_with("Closing one of Rampant's makes room too."),
            "{hint}"
        );
        let labels: Vec<_> = wait.closers.iter().map(Closer::label).collect();
        assert_eq!(labels, ["Close b's device", "Close c's device"]);
    }
}
