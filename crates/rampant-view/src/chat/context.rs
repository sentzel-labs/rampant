//! How full a chat's context is and what the chat used, as the composer's
//! context popover gives the figures.

use rampant_model::{ContextUsage, Harness};
use rampant_protocol::ChatUsage;

/// The figures of a context `tokens` big in a window of `window`, as the
/// popover gives them: the total, what it holds once the harness says,
/// and where it compacts.
#[derive(Clone, Debug, PartialEq)]
pub struct Figures {
    pub tokens: u64,
    pub window: u64,
    /// Of `tokens`, the system prompt, tools and the like.
    pub system: Option<u64>,
    /// The size it compacts at, if it does.
    pub compacts_at: Option<u64>,
    /// Whether the harness reports what the context is made of.
    pub split: bool,
}

impl Figures {
    /// The figures of `context`, once both its size and the model's
    /// window are known.
    pub fn of(context: &ContextUsage, harness: Harness) -> Option<Self> {
        let (tokens, window) = (context.tokens?, context.window.filter(|w| *w > 0)?);
        let split = harness.caps().context_split;
        let (system, compacts_at) = match split {
            true => (context.system, context.compacts_at),
            false => (None, None),
        };
        Some(Self {
            tokens,
            window,
            system,
            compacts_at,
            split,
        })
    }

    /// How full it is, from 0 to 1.
    pub fn full(&self) -> f32 {
        (self.tokens as f32 / self.window as f32).min(1.)
    }

    /// What it holds, once the harness says: messages, then tools and
    /// the system prompt.
    pub fn parts(&self) -> Option<[(&'static str, String); 2]> {
        let system = self.system?;
        Some([
            ("Messages", ktok(self.tokens.saturating_sub(system))),
            ("Tools and system", ktok(system.min(self.tokens))),
        ])
    }

    /// The note under the figures.
    pub fn foot(&self) -> Option<String> {
        match (self.split, self.compacts_at) {
            (false, _) => None,
            (true, Some(at)) => Some(format!("Compacts automatically at about {}", ktok(at))),
            (true, None) => Some("As of the agent's latest model call or compaction".into()),
        }
    }
}

pub fn usage_rows(usage: &ChatUsage) -> Vec<(&'static str, String)> {
    let mut rows = vec![("Tokens in", ktok(usage.input))];
    if usage.cached > 0 {
        rows.push(("Of those, cached", ktok(usage.cached)));
    }
    rows.push(("Tokens out", ktok(usage.output)));
    rows.extend(cost_in_words(usage).map(|cost| ("Cost", cost)));
    rows
}

/// What it cost, as far as that is known.
pub fn cost_in_words(usage: &ChatUsage) -> Option<String> {
    Some(match usage.cost_usd? {
        // Free as far as is known says nothing of the rest.
        ..=0. if usage.cost_partial => return None,
        ..0.005 if usage.cost_partial => "at least a fraction of a cent".to_owned(),
        cost if usage.cost_partial => format!("at least {}", cost_amount(cost)),
        ..=0. => "$0".to_owned(),
        ..0.005 => "under $0.01".to_owned(),
        cost => format!("about {}", cost_amount(cost)),
    })
}

/// `cost` in dollars, without cents from a hundred up.
pub fn cost_amount(cost: f64) -> String {
    if cost < 99.995 {
        return format!("${cost:.2}");
    }
    let whole = format!("{cost:.0}");
    let mut out = String::from("$");
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What the figures leave out or don't say by themselves.
pub fn usage_notes(usage: &ChatUsage) -> Vec<&'static str> {
    let cost = (cost_in_words(usage).is_some())
        .then_some("Cost is the agent's estimate at API prices, not what a subscription charges.");
    let continued = (usage.continued)
        .then_some("Leaves out the earlier conversation this chat continues from.");
    cost.into_iter().chain(continued).collect()
}

/// Tokens in thousands, or tenths of millions or billions from one up,
/// rounded: `148k`, `1M`, `1.2M`, `4.1B`; fewer than 500 as they are.
pub fn ktok(n: u64) -> String {
    let tenths = |tenth: u64, unit: &str| {
        let tenths = (n + tenth / 2) / tenth;
        match tenths % 10 {
            0 => format!("{}{unit}", tenths / 10),
            t => format!("{}.{t}{unit}", tenths / 10),
        }
    };
    match n {
        0..500 => n.to_string(),
        500..999_500 => format!("{}k", (n + 500) / 1_000),
        999_500..999_950_000 => tenths(100_000, "M"),
        _ => tenths(100_000_000, "B"),
    }
}
