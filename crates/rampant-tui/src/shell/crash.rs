//! The banner about crash reports written since the user last saw one,
//! as the desktop app's `shell/crash_banner.rs` shows it: panics of any of
//! Rampant's binaries on this channel ([`rampant_core::crash`]). Showing
//! the report (Shift+C) or dismissing the banner (Shift+D) marks it and
//! every older report seen; one written later shows at the next launch.

use std::path::{Path, PathBuf};

use rampant_core::crash::{self, Report};

use super::banner::Banner;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// The newest unseen report, read once at startup.
#[derive(Clone, Debug)]
pub struct Notice {
    dir: PathBuf,
    report: Report,
    /// How many reports are unseen.
    count: usize,
    first_line: String,
}

impl Notice {
    /// The notice for the unseen reports in `dir`, if any.
    pub fn scan(dir: PathBuf) -> Option<Self> {
        let unseen = crash::unseen(&dir);
        let report = unseen.first()?.clone();
        Some(Self {
            first_line: report.first_line(),
            count: unseen.len(),
            report,
            dir,
        })
    }

    pub fn banner(&self) -> Banner {
        let mut text = format!("{} crashed last time.", self.report.binary);
        if self.count > 1 {
            text = format!("{text} {} crash logs since you last looked.", self.count);
        }
        if !self.first_line.is_empty() {
            text = format!("{text} {}", self.first_line);
        }
        Banner {
            tone: Tone::Bad,
            text,
            key: Some(("C", "show the log · D dismiss")),
        }
    }

    /// Marks it and every older report seen.
    pub fn seen(&self) {
        if let Err(e) = crash::mark_seen(&self.dir, &self.report) {
            eprintln!("rampant-tui: cannot mark crash reports seen: {e}");
        }
    }

    /// Shows the report in the file viewer, marking it seen.
    pub fn show(&self, out: &mut Out) {
        self.seen();
        let path = &self.report.path;
        let root = path.parent().unwrap_or(Path::new("/"));
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let view = crate::pickers::viewer::FileView::open(root, &name.unwrap_or_default(), None);
        out.ui(Ui::Open(Box::new(view)));
        out.ui(Ui::FocusMain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unseen_report_shows_until_shown_or_dismissed() {
        let dir = tempfile::tempdir().unwrap();
        let crashes = dir.path().join("crashes");
        std::fs::create_dir_all(&crashes).unwrap();
        assert!(Notice::scan(crashes.clone()).is_none());
        let name = "20261207T070000.000Z-rampantd-1.txt";
        std::fs::write(crashes.join(name), "panicked at 'boom'\nmore\n").unwrap();
        let notice = Notice::scan(crashes.clone()).expect("a notice");
        let banner = notice.banner();
        assert_eq!(
            banner.text,
            "rampantd crashed last time. panicked at 'boom'"
        );
        let mut out = Out::default();
        notice.show(&mut out);
        assert!(matches!(out.ui.first(), Some(Ui::Open(_))));
        assert!(Notice::scan(crashes).is_none());
    }
}
