//! Run-local provider controls. Only the requesting connection receives a
//! browser URL. Status changes reach Live without becoming transcript events.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rampant_model::{Harness, RunSeq, RunState, SessionId};
use rampant_protocol::{BrowserAuth, FetchBody, FetchError, McpKey, McpServer, McpStatus};
use rampant_shim_protocol::{PRIVATE_PREFIX, PrivateLine, Request};
use serde_json::{Value, json};

use crate::{Shared, live::Link, sink::RunKey};

mod interactive;

pub(crate) const RPC_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) use interactive::interaction;

type Servers = BTreeMap<McpKey, McpServer>;

#[derive(Default)]
pub(crate) struct Controls {
    serial: Mutex<()>,
    pending: Mutex<BTreeMap<String, mpsc::Sender<Value>>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    servers: Servers,
    callback: Option<McpKey>,
}

fn failed() -> FetchError {
    FetchError::Internal {
        message: "MCP request failed".into(),
    }
}

impl Controls {
    pub fn disconnected(&self, shared: &Shared, key: &RunKey) {
        self.pending.lock().unwrap().clear();
        let mut state = self.state.lock().unwrap();
        if !state.servers.is_empty()
            && let Some(run) = crate::source::parse_run(&key.1)
        {
            state.servers.clear();
            state.publish(shared, &key.0, run);
        }
    }

    pub fn receive(&self, line: PrivateLine) {
        let Ok(frame) = serde_json::from_slice::<Value>(&line.0) else {
            return;
        };
        if let Some(id) = frame["id"]
            .as_str()
            .or_else(|| frame["response"]["request_id"].as_str())
            && let Some(tx) = self.pending.lock().unwrap().remove(id)
        {
            let _ = tx.send(frame);
        }
    }

    fn call(&self, link: &Arc<Link>, request: Value) -> Result<Value, FetchError> {
        self.call_while_connected(link, request, || false)
    }

    fn call_while_connected(
        &self,
        link: &Arc<Link>,
        mut request: Value,
        disconnected: impl Fn() -> bool,
    ) -> Result<Value, FetchError> {
        let id = format!("{PRIVATE_PREFIX}{}", ulid::Ulid::generate());
        let claude = request["type"] == "control_request";
        request[if claude { "request_id" } else { "id" }] = json!(id);
        let mut bytes = request.to_string().into_bytes();
        bytes.push(b'\n');
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let sent = link.writer().send(&Request::Private(PrivateLine(bytes)));
        let reply = if !sent {
            None
        } else if let Some(handle) = request["rampant_interaction"]
            .as_str()
            .filter(|_| request.get("reply").is_some())
        {
            // A live shim controller can outlast the client that clicked.
            // Revoke only that client's undelivered RPC, leaving the prompt open.
            let deadline = std::time::Instant::now() + RPC_TIMEOUT;
            loop {
                match rx.recv_timeout(Duration::from_millis(10)) {
                    Ok(frame) => break Some(frame),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if disconnected() || std::time::Instant::now() >= deadline {
                            let revoke =
                                json!({"id":id,"rampant_interaction":handle,"revoke":true});
                            link.writer().send(&Request::Private(PrivateLine(
                                revoke.to_string().into_bytes(),
                            )));
                            break None;
                        }
                    }
                }
            }
        } else {
            rx.recv_timeout(RPC_TIMEOUT).ok()
        };
        self.pending.lock().unwrap().remove(&id);
        let mut frame = reply.ok_or_else(failed)?;
        if claude && frame["response"]["subtype"] == "success" {
            Ok(frame["response"]["response"].take())
        } else if !claude && frame["result"].is_object() {
            Ok(frame["result"].take())
        } else {
            Err(failed())
        }
    }
}

impl State {
    fn publish(&self, shared: &Shared, session: &str, run: RunSeq) {
        shared
            .engine
            .mcp(session, run, self.servers.values().cloned().collect());
    }

    fn complete(&mut self, key: McpKey, success: bool) {
        if let Some(row) = self.servers.get_mut(&key)
            && row.status == McpStatus::NeedsSignIn
        {
            row.sign_in_failed = !success;
            if success {
                row.status = McpStatus::Connecting;
            }
        }
    }
}

fn server(value: &Value) -> Option<McpServer> {
    use McpStatus::*;
    let name = value["name"].as_str()?.to_owned();
    let status = match value["status"].as_str() {
        Some("connected") => Connected,
        Some("pending") => Connecting,
        Some("disabled") => Disabled,
        Some("needs-auth") => NeedsSignIn,
        Some("failed") => Failed,
        _ => Unknown,
    };
    let can_sign_in = value["sessionProxied"] != true
        && matches!(
            value["transport"]
                .as_str()
                .or_else(|| value["config"]["type"].as_str()),
            Some("sse" | "http" | "claudeai-proxy")
        );
    // Claude Code names where a server's definition came from; a name can
    // look like a connector's without being one.
    let account = value["scope"] == "claudeai" || value["source"] == "claudeai";
    Some(McpServer {
        key: McpKey {
            name,
            environment: None,
        },
        status,
        can_sign_in,
        sign_in_failed: false,
        account,
    })
}

fn claude(request: Value) -> Value {
    json!({"type":"control_request", "request":request})
}

pub(crate) fn fetch(
    shared: &Shared,
    session: SessionId,
    run: RunSeq,
    sign_in: Option<McpKey>,
    callback: Option<BrowserAuth>,
) -> Result<FetchBody, FetchError> {
    let done = FetchBody::Mcp {
        browser: None,
        callback_expected: false,
    };
    let session = session.to_string();
    let key = (session.clone(), run.0.to_string());
    let link = shared
        .state()
        .conns
        .get(&key)
        .cloned()
        .ok_or(FetchError::NotFound {})?;
    if !link
        .features
        .contains(rampant_shim_protocol::Features::PRIVATE_RPC)
    {
        return Err(FetchError::NotFound {});
    }
    let controls = &link.mcp;
    let _guard = controls.serial.lock().unwrap();
    let live = shared.engine.live(&session).map_err(|_| failed())?;
    if live.run != (RunState::Running { run }) {
        return Err(FetchError::NotFound {});
    }
    match crate::harness::session_harness(&shared.db(), &session).map_err(|_| failed())? {
        Harness::Claude => {}
        Harness::Pi => return Err(FetchError::NotFound {}),
    }
    let call = |request| controls.call(&link, request);
    let mut state = controls.state.lock().unwrap();
    if let Some(url) = callback {
        let key = sign_in.ok_or_else(failed)?;
        if state.callback.as_ref() != Some(&key) || !url.is_callback() {
            return Err(failed());
        }
        state.callback = None;
        drop(state);
        call(claude(
            json!({"subtype":"mcp_oauth_callback_url","serverName":key.name,"callbackUrl":url.as_str()}),
        ))?;
        call(claude(
            json!({"subtype":"mcp_reconnect","serverName":key.name}),
        ))?;
        return Ok(done);
    }
    if let Some(key) = sign_in {
        let row = state
            .servers
            .get_mut(&key)
            .filter(|s| s.can_sign_in && s.status == McpStatus::NeedsSignIn)
            .ok_or_else(failed)?;
        row.sign_in_failed = false;
        state.callback = None;
        state.publish(shared, &session, run);
        drop(state);
        let mut callback_expected = false;
        let response = call(claude(
            json!({"subtype":"mcp_authenticate","serverName":key.name,"liveReply":true}),
        ))?;
        if response["requiresUserAction"] == false {
            let mut state = controls.state.lock().unwrap();
            state.complete(key, true);
            state.publish(shared, &session, run);
            return Ok(done);
        }
        if response["requiresUserAction"] != true {
            return Err(failed());
        }
        if response["callbackExpected"] != false {
            callback_expected = true;
            controls.state.lock().unwrap().callback = Some(key);
        }
        let url = response["authUrl"].clone();
        return Ok(FetchBody::Mcp {
            callback_expected,
            browser: Some(
                BrowserAuth::try_from(url.as_str().ok_or_else(failed)?.to_owned())
                    .map_err(|_| failed())?,
            ),
        });
    }
    drop(state);
    let mut servers = Servers::new();
    let page = call(claude(json!({"subtype":"mcp_status","liveReply":true})))?;
    for entry in page["mcpServers"].as_array().ok_or_else(failed)? {
        if let Some(row) = server(entry) {
            servers.insert(row.key.clone(), row);
        }
    }
    let mut state = controls.state.lock().unwrap();
    for row in servers.values_mut() {
        row.sign_in_failed = row.status == McpStatus::NeedsSignIn
            && state
                .servers
                .get(&row.key)
                .is_some_and(|s| s.sign_in_failed);
    }
    state.servers = servers;
    state.publish(shared, &session, run);
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_account_connectors_by_scope_not_name() {
        let row = |v| server(&v).unwrap().account;
        assert!(row(json!({"name":"claude.ai Gmail","status":"needs-auth",
            "transport":"claudeai-proxy","scope":"claudeai","source":"claudeai"})));
        assert!(row(
            json!({"name":"Gmail","status":"needs-auth","source":"claudeai"})
        ));
        assert!(!row(json!({"name":"claude.ai Gmail","status":"needs-auth",
            "transport":"http","scope":"user","source":"user"})));
    }
}
