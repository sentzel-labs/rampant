//! Provider-initiated requests use the same controller-only channel as MCP
//! discovery. The shim owns the original envelope across daemon restarts.
use super::{BrowserAuth, FetchBody, FetchError, RunState, SessionId, Shared, Value, failed, json};
use rampant_model::{Request, RequestId};
use rampant_protocol::interaction::{Decision, Kind, Prompt, fields, valid};

pub(crate) fn interaction(
    shared: &Shared,
    session: SessionId,
    request: RequestId,
    decision: Decision,
    expires: std::time::SystemTime,
    disconnected: impl Fn() -> bool,
) -> Result<FetchBody, FetchError> {
    let session = session.to_string();
    let run = request.run;
    let key = (session.clone(), run.0.to_string());
    let link = shared.state().conns.get(&key).cloned().ok_or_else(failed)?;
    if !link
        .features
        .contains(rampant_shim_protocol::Features::INTERACTIONS)
    {
        return Err(failed());
    }
    let controls = &link.mcp;
    // The shim answers these directly, even while the provider is
    // waiting for consent and cannot answer a status poll.
    let call = |v| {
        if disconnected() || expires <= std::time::SystemTime::now() {
            return Err(failed());
        }
        controls.call_while_connected(&link, v, &disconnected)
    };
    let handle = &request.provider;
    let live = shared.engine.live(&session).map_err(|_| failed())?;
    if live.run != (RunState::Running { run })
        || !live
            .open_requests
            .iter()
            .any(|r| r.id == request && matches!(r.req, Request::Interactive {}))
    {
        return Err(failed());
    }
    let frame = call(json!({"rampant_interaction":handle}))?;
    let prompt = describe(&frame).unwrap_or_else(|| Prompt {
        title: "Unable to show this request".into(),
        message: "The request is invalid or no longer current.".into(),
        detail: Value::Null,
        kind: Kind::Invalid,
    });
    let mut body = FetchBody::Interaction {
        prompt: None,
        browser: None,
    };
    match decision {
        Decision::Inspect => {
            body = FetchBody::Interaction {
                prompt: Some(Box::new(prompt)),
                browser: None,
            }
        }
        Decision::Open if matches!(prompt.kind, Kind::Browser) => {
            body = FetchBody::Interaction {
                prompt: None,
                browser: Some(destination(params(&frame)).ok_or_else(failed)?),
            }
        }
        _ => {
            let (outcome, reply) = answer(&frame, &prompt.kind, decision).ok_or_else(failed)?;
            // A queued answer must expire before the private RPC times out.
            let expires_us = expires
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| failed())?
                .as_micros();
            call(
                json!({"rampant_interaction":handle,"outcome":outcome,"reply":reply,"expires_us":expires_us}),
            )?;
        }
    }
    Ok(body)
}

fn params(frame: &Value) -> &Value {
    &frame["request"]
}

fn destination(p: &Value) -> Option<BrowserAuth> {
    let url = BrowserAuth::try_from(p["url"].as_str()?.to_owned()).ok()?;
    (!url.is_callback()).then_some(url)
}

fn describe(frame: &Value) -> Option<Prompt> {
    if frame["type"] != "control_request" {
        return None;
    }
    let p = params(frame);
    if p["subtype"] == "request_user_dialog" {
        let payload = &p["payload"];
        let (title, message, choices) = match p["dialog_kind"].as_str()? {
            "resume_return" => (
                "Resume session",
                format!(
                    "This session has about {:.0} tokens. Compact the history before resuming?",
                    payload["estimatedTokens"].as_f64()?
                ),
                vec![
                    ("compact", "Compact"),
                    ("continue", "Keep full history"),
                    ("dismiss", "Dismiss"),
                    ("never", "Never ask again"),
                ],
            ),
            "refusal_fallback_prompt" => {
                let model = |key: &str| payload[key].as_str().filter(|s| !s.trim().is_empty());
                let mut message = format!(
                    "{} declined this request. Retry with {}?",
                    model("originalModel")?,
                    model("fallbackModel")?
                );
                if let Some(guidance) = payload["guidanceText"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    message.push_str("\n\n");
                    message.push_str(guidance);
                }
                (
                    "Try another model?",
                    message,
                    vec![
                        ("retry_fallback", "Retry with fallback"),
                        ("edit_prompt", "Edit prompt"),
                    ],
                )
            }
            _ => return None,
        };
        return Some(Prompt {
            title: title.into(),
            message,
            detail: Value::Null,
            kind: Kind::Dialog(
                choices
                    .into_iter()
                    .map(|(key, label)| (key.into(), label.into()))
                    .collect(),
            ),
        });
    }
    let server = p["mcp_server_name"].as_str()?;
    if server.trim().is_empty() {
        return None;
    }
    if p["mode"] == "url" {
        let url = destination(p)?;
        let origin = url.origin();
        return Some(Prompt {
            title: format!("Open a page for {server}?"),
            message: origin,
            detail: Value::Null,
            kind: Kind::Browser,
        });
    }
    if p.get("mode").is_some() && p["mode"] != "form" || !p["url"].is_null() {
        return None;
    }
    let schema = &p["requested_schema"];
    let message = p["message"].as_str()?.to_owned();
    let fields = if schema.is_null() {
        vec![]
    } else {
        fields(schema)?
    };
    Some(Prompt {
        title: format!("Request from {server}"),
        message,
        detail: Value::Null,
        kind: Kind::Form(fields),
    })
}

fn answer(frame: &Value, kind: &Kind, decision: Decision) -> Option<(&'static str, Value)> {
    let outcome = match decision {
        Decision::Decline => "decline",
        Decision::Cancel => "cancel",
        _ => "accept",
    };
    let p = params(frame);
    if matches!(decision, Decision::Cancel) {
        return Some((
            outcome,
            rampant_run::interaction::cancel(frame, rampant_run::interaction::Cancellation::User),
        ));
    }
    if frame["type"] != "control_request" {
        return None;
    }
    let response = if p["subtype"] == "request_user_dialog" {
        match (kind, decision) {
            (Kind::Dialog(options), Decision::Choose(result))
                if options.iter().any(|(id, _)| id == &result) =>
            {
                json!({"behavior":"completed","result":result})
            }
            _ => return None,
        }
    } else {
        match (kind, decision) {
            (Kind::Form(fields), Decision::Submit(content)) if valid(fields, &content) => {
                json!({"action":"accept","content":content})
            }
            (Kind::Browser, Decision::Opened(url)) if destination(p).as_ref() == Some(&url) => {
                json!({"action":"accept"})
            }
            (_, Decision::Decline) => json!({"action":outcome}),
            _ => return None,
        }
    };
    let reply = json!({"type":"control_response","response":{"request_id":frame["request_id"],"subtype":"success","response":response}});
    Some((outcome, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elicitation(request: Value) -> Value {
        let mut frame = json!({"type":"control_request","request_id":"r1","request":{
            "subtype":"elicitation","mcp_server_name":"docs","message":"Continue?"}});
        for (key, value) in request.as_object().unwrap() {
            frame["request"][key] = value.clone();
        }
        frame
    }

    #[test]
    fn only_a_handoff_for_the_requested_destination_can_accept_a_url() {
        let frame = elicitation(
            json!({"mode":"url","url":"https://example.invalid/login?state=secret","message":"secret"}),
        );
        let prompt = describe(&frame).unwrap();
        assert!(!serde_json::to_string(&prompt).unwrap().contains("secret"));
        assert!(answer(&frame, &prompt.kind, Decision::Allow).is_none());
        assert!(
            answer(
                &frame,
                &prompt.kind,
                Decision::Opened(
                    BrowserAuth::try_from("https://example.invalid/login".to_owned()).unwrap()
                )
            )
            .is_none()
        );
        let (_, reply) = answer(
            &frame,
            &prompt.kind,
            Decision::Opened(destination(params(&frame)).unwrap()),
        )
        .unwrap();
        assert_eq!(
            reply,
            json!({"type":"control_response","response":{"request_id":"r1","subtype":"success","response":{"action":"accept"}}})
        );
    }

    #[test]
    fn a_frame_that_is_not_a_claude_request_is_not_offered() {
        let frame = json!({"id":1,"method":"mcpServer/elicitation/request","params":{"serverName":"docs","message":"Run?"}});
        assert!(describe(&frame).is_none());
        assert!(answer(&frame, &Kind::Invalid, Decision::Decline).is_none());
    }

    #[test]
    fn callback_hosts_cover_all_loopback_addresses() {
        assert!(destination(&json!({"url":"http://127.0.0.2/cb?code=SECRET"})).is_none());
    }

    #[test]
    fn explicit_null_mode_is_not_a_supported_wire_mode() {
        let frame =
            elicitation(json!({"mode":null,"requested_schema":{"type":"object","properties":{}}}));
        assert!(describe(&frame).is_none());
    }

    #[test]
    fn malformed_modes_and_unsafe_urls_cannot_be_approved() {
        for p in [
            json!({"mode":"url","url":"file:///tmp/x"}),
            json!({"mode":"url","url":"http://localhost/cb?code=sensitive"}),
            json!({"mode":"future"}),
            json!({"mode":"form","requested_schema":{"type":"object","properties":{},"required":["missing"]}}),
        ] {
            assert!(describe(&elicitation(p)).is_none());
        }
    }
}
