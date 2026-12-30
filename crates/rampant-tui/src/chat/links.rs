//! Where a link in a transcript goes, as the desktop's chat sends it.
//!
//! - A picture, by attachment or path, opens in the picture viewer.
//! - A pasted text opens in its view.
//! - A file a reply cites ([`timeline::cites`]), or a link to one by path
//!   or `file://` URL: in the changes panel's file mode at its line when
//!   it is in the chat's worktree, an HTML page without a line in the
//!   system browser, any other file in the file viewer. On a server, the
//!   server's file.
//! - A commit's hash: the changes panel on that commit.
//! - A session's link opens it, a web page goes to the system browser,
//!   another scheme's link (`mailto:`) to its app
//!   ([`crate::history::archive::open_link`]).

use std::path::Path;

use rampant_model::SessionId;
use rampant_protocol::ChangeScope;

use super::timeline::cites::Target;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Out, Ui};

/// The chat a link is in: its session, worktree and directory.
#[derive(Clone, Debug)]
pub struct Place {
    pub session: SessionId,
    pub worktree: Option<rampant_protocol::WorktreeRef>,
    pub cwd: Option<String>,
}

impl Place {
    pub fn of(session: SessionId, data: &super::Data) -> Self {
        Self {
            session,
            worktree: data.worktree.clone(),
            cwd: data.dirs.first().cloned(),
        }
    }
}

/// Opens `url`, a link in the transcript of the chat at `at`.
pub fn open(ctx: &Ctx, at: &Place, url: String, out: &mut Out) {
    let store = super::composer::pasted::store(ctx);
    if let Some(path) = crate::external::picture::local(&url, store) {
        crate::external::picture::Viewer::open(ctx, &path, out);
        return;
    }
    if super::composer::pasted::open_link(ctx, &url, out) {
        return;
    }
    let target = Target::of(&url).or_else(|| file_target(ctx, at, &url));
    match target {
        Some(Target::File { path, line }) => open_file(ctx, at, &path, line, out),
        Some(Target::Commit(oid)) => open_commit(at, oid, out),
        None if crate::remote::files::open_link(ctx, &url, out) => {}
        None => crate::history::archive::open_link(ctx, url, out),
    }
}

/// A link's target by path or `file://` URL, if it names a file here.
fn file_target(ctx: &Ctx, at: &Place, url: &str) -> Option<Target> {
    if ctx.env.server.is_some() {
        return None;
    }
    let cite = markup::file_links::parse(url, false)?;
    let path = match cite.path.starts_with('/') {
        true => cite.path,
        false => {
            let root = at.worktree.as_ref().map(|w| w.path.as_str());
            [at.cwd.as_deref(), root]
                .into_iter()
                .flatten()
                .map(|dir| Path::new(dir).join(&cite.path))
                .find(|p| p.exists())?
                .to_string_lossy()
                .into_owned()
        }
    };
    Path::new(&path).exists().then_some(Target::File {
        path,
        line: cite.line,
    })
}

/// The chat's worktree, and `path` relative to it if it is inside.
fn in_worktree(at: &Place, path: &str) -> Option<(rampant_protocol::WorktreeRef, Option<String>)> {
    let worktree = at.worktree.clone()?;
    let rel = (path.strip_prefix(worktree.path.trim_end_matches('/')))
        .and_then(|rest| rest.strip_prefix('/'))
        .map(str::to_owned);
    Some((worktree, rel))
}

fn open_file(ctx: &Ctx, at: &Place, path: &str, line: Option<u32>, out: &mut Out) {
    if ctx.env.server.is_some() {
        if !crate::remote::files::open_path(ctx, path, out) {
            out.message(Tone::Plain, "That file is on a server not connected");
        }
        return;
    }
    let file = Path::new(path);
    if !file.exists() {
        out.message(Tone::Plain, format!("{} isn't there any more", name(path)));
        return;
    }
    if file.is_dir() {
        // Revealed, as the desktop's chat does.
        out.effect(crate::app::Effect::OpenUrl(path.to_owned()));
        return;
    }
    let html = path.ends_with(".html") || path.ends_with(".htm");
    if html && line.is_none() {
        out.effect(crate::app::Effect::OpenUrl(format!("file://{path}")));
        return;
    }
    if let Some((worktree, Some(rel))) = in_worktree(at, path) {
        let back = Some(Item::Session(at.session));
        let view =
            crate::changes::ChangesView::new(worktree, Some(at.session), back).at_file(&rel, line);
        out.ui(Ui::Open(Box::new(view)));
        return;
    }
    let (dir, shown) = match (file.parent(), file.file_name()) {
        (Some(dir), Some(name)) => (dir, name.to_string_lossy().into_owned()),
        _ => (Path::new("/"), path.to_owned()),
    };
    let at = line.map(|n| n as usize);
    let view = crate::pickers::viewer::FileView::open(dir, &shown, at);
    out.ui(Ui::Open(Box::new(view)));
}

fn open_commit(at: &Place, oid: String, out: &mut Out) {
    let Some((worktree, _)) = in_worktree(at, "") else {
        out.message(
            Tone::Plain,
            "This chat has no worktree to show the commit in",
        );
        return;
    };
    let back = Some(Item::Session(at.session));
    let view = crate::changes::ChangesView::new(worktree, Some(at.session), back).at_scope(
        ChangeScope::Commits {
            first: oid.clone(),
            last: oid,
        },
    );
    out.ui(Ui::Open(Box::new(view)));
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
