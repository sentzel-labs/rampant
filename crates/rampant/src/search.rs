//! `rampant ctl search`: searches every harness's past sessions, as the terminal UI's
//! palette does, and prints each hit as a line of JSON.

use std::time::Instant;

use anyhow::{Result, bail};
use rampant_core::channel::ChannelPaths;
use rampant_protocol::{FetchBody, FetchReq};

use crate::rampantd::Rampantd;

pub fn run(paths: &ChannelPaths, query: &str, limit: u32) -> Result<()> {
    let mut rampantd = Rampantd::connect(paths)?;
    let asked = Instant::now();
    let what = FetchReq::SearchHistory {
        query: query.to_owned(),
        limit,
        profile: None,
    };
    match rampantd.fetch(what)? {
        Ok(FetchBody::SearchHistory { hits, indexing }) => {
            for hit in &hits {
                println!("{}", serde_json::to_string(hit)?);
            }
            eprintln!(
                "rampant: {} hits in {:.1?}{}",
                hits.len(),
                asked.elapsed(),
                if indexing { " (still indexing)" } else { "" }
            );
            Ok(())
        }
        Ok(other) => bail!(crate::unexpected("fetch result", other)),
        Err(e) => bail!(crate::fetch_failed("search", e)),
    }
}
