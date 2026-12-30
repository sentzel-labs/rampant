use super::*;

type Answer = Result<rampant_protocol::BrowserReply, String>;

/// What the app was asked to show and hasn't answered.
pub(super) struct Asked {
    app: ConnId,
    reply: Sender<Answer>,
}

impl Actor {
    /// Asks the app to show `open`'s page beside its chat, and has its
    /// answer go to `reply`. With no app connected there is nothing to
    /// show it in, which is no failure: agents' calls use rampantd's own
    /// headless page, and the user's preview opens when they come back.
    pub(super) fn ask_app(
        &mut self,
        mut open: rampant_protocol::OpenBrowser,
        reply: Sender<Answer>,
    ) {
        if let Err(e) = self.browser_store(open.session) {
            let _ = reply.send(Err(e.into()));
            return;
        }
        let Some(app) = self
            .welcomed
            .values()
            .find(|c| c.is_app() && !c.is_closed())
        else {
            let _ = reply.send(Ok(Default::default()));
            return;
        };
        self.next_browser_call += 1;
        let call = self.next_browser_call;
        open.call = Some(call);
        if app.push_global(ServerMsg::OpenBrowser(open)) {
            let app = app.id;
            self.browser_calls.insert(call, Asked { app, reply });
        } else {
            let _ = reply.send(Err("the Rampant app disconnected".into()));
        }
    }

    /// Passes on what the app on `conn` answered to `call`.
    pub(super) fn app_answered(&mut self, conn: ConnId, call: u64, result: Answer) {
        if self.browser_calls.get(&call).is_some_and(|a| a.app == conn)
            && let Some(asked) = self.browser_calls.remove(&call)
        {
            let _ = asked.reply.send(result);
        }
    }

    /// Forgets what the app on a connection that closed won't answer.
    pub(super) fn end_browser_calls(&mut self, closed: ConnId) {
        self.browser_calls.retain(|_, asked| asked.app != closed);
    }

    /// The cookie store of `session`'s headless page: its project's. Only a
    /// main chat that the app could show has a page.
    pub(super) fn browser_store(
        &self,
        session: SessionId,
    ) -> Result<rampant_browser::Store, &'static str> {
        let session = self
            .index
            .sessions
            .get(&session)
            .ok_or("unknown browser session")?;
        if session.side_chat_of.is_some()
            || matches!(
                session.disposition,
                Some(rampant_protocol::Disposition::Archived { .. })
            )
            || !self.index.known.contains(&session.profile)
        {
            return Err("the session has no available main chat");
        }
        Ok(match &session.project {
            Some(project) => rampant_browser::Store::Project(project.0.clone()),
            None => rampant_browser::Store::Apart,
        })
    }
}
