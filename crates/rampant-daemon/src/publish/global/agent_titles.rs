//! What the agents named the sessions rampantd lists before their actors
//! load, which read the same from the agents' files as they run
//! ([`crate::harness::Observer`]). Each store is read once, when the first
//! session that needs it is listed: Claude's and Pi's names as the history
//! index last read them from their transcripts.

use std::collections::HashMap;
use std::path::PathBuf;

use rampant_model::Harness;

/// Names by provider session.
type Names = HashMap<String, String>;

pub(super) struct AgentTitles {
    /// The history index.
    index: PathBuf,
    /// Claude's and Pi's, by harness.
    indexed: HashMap<Harness, Names>,
}

impl AgentTitles {
    pub(super) fn new(index: PathBuf) -> Self {
        Self {
            index,
            indexed: HashMap::new(),
        }
    }

    /// The name `harness` gave provider session `provider`, if it gave one.
    pub(super) fn get(&mut self, harness: Harness, provider: &str) -> Option<String> {
        let index = &self.index;
        let names = self.indexed.entry(harness).or_insert_with(|| {
            rampant_history::index::Searcher::open(index)
                .and_then(|s| s.named_titles(harness))
                .unwrap_or_default()
        });
        names.get(provider).cloned()
    }
}
