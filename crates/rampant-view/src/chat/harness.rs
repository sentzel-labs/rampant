//! Whether a session's harness can run, as rampantd says, and the fix
//! when it can't.

use rampant_model::Harness;
use rampant_protocol::{Availability, HarnessRow};

/// Whether rampantd can start `harness`'s agents, as `rows` from its
/// `DaemonRow` say. Claude's can run until rampantd says otherwise; no other
/// can before it says.
pub fn availability(rows: &[HarnessRow], harness: Harness) -> Availability {
    rows.iter().find(|h| h.harness == harness).map_or(
        if harness == Harness::Claude {
            Availability::Ready {}
        } else {
            Availability::Missing {
                path: String::new(),
            }
        },
        |h| h.availability.clone(),
    )
}

/// Why `harness` can't run, and what fixes it; `None` if it can.
pub fn unavailable(harness: Harness, availability: &Availability) -> Option<(String, String)> {
    let name = harness.as_str();
    let install = match harness {
        Harness::OpenCode => "Install OpenCode 2.x",
        Harness::Agy => "Install the Antigravity CLI",
        _ => "Install it",
    };
    Some(match availability {
        Availability::Ready {} => return None,
        Availability::Missing { .. } => (format!("{name} isn't installed"), install.to_owned()),
        Availability::Unavailable { reason } => (reason.clone(), String::new()),
        Availability::SignedOut { .. } => (
            format!("{name} isn't signed in"),
            "Sign in to it".to_owned(),
        ),
    })
}
