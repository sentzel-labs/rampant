//! `rampant ctl peek`: fetches a session's hover preview, as the terminal UI does, and
//! prints it as JSON. It subscribes to nothing and marks nothing seen.

use anyhow::{Result, bail};
use rampant_core::channel::ChannelPaths;
use rampant_model::SessionId;
use rampant_protocol::{FetchBody, FetchError, FetchReq};

use crate::rampantd::Rampantd;

/// Prints the preview; `false` if there is no such session.
pub fn run(paths: &ChannelPaths, session: &str) -> Result<bool> {
    let session: SessionId = session.parse().map_err(anyhow::Error::msg)?;
    let what = FetchReq::Peek {
        session,
        tail: 0,
        preview: true,
        before: None,
    };
    match Rampantd::connect(paths)?.fetch(what)? {
        Ok(FetchBody::Peek {
            preview: Some(preview),
            ..
        }) => {
            println!("{}", serde_json::to_string_pretty(&preview)?);
            Ok(true)
        }
        Ok(FetchBody::Peek { preview: None, .. }) => {
            bail!("this rampantd doesn't serve previews; restart it")
        }
        Ok(other) => bail!(crate::unexpected("fetch result", other)),
        Err(FetchError::NotFound {}) => {
            eprintln!("rampant: no session {session}");
            Ok(false)
        }
        Err(e) => bail!(crate::fetch_failed("peek", e)),
    }
}
