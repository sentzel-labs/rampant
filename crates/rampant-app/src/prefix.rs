//! The ⌃F prefix, like tmux's: ⌃F arms it and the next key runs one
//! command of the keymap and is never typed.
//!
//! While armed, focus is on the prefix's own element, which takes no text
//! input, so the next key reaches neither the focused terminal nor an
//! input method. A command runs as an action dispatched from the focus the
//! prefix was armed from, as if bound there. Escape, an unknown key, a
//! click, a focus change or the window going inactive disarm it.
//!
//! A key that starts sequences, as `a` does `a c`, keeps the prefix armed
//! for the key after it. One whose commands all repeat, as `r` resizing
//! with `h j k l` does, stays on for more until any other key; its
//! commands run from the prefix itself, which keeps focus.
//!
//! While armed, a [`strip`] takes the status bar's place, naming the
//! sequence's keys once its first is pressed. `?`, unless a binding takes
//! it, opens the [`card`] of every key and leaves the prefix armed
//! for the key that follows.

use std::collections::BTreeMap;

use gpui::{
    App, Div, FocusHandle, FontWeight, KeyBinding, Keystroke, Modifiers, NoAction, Pixels,
    ScrollHandle, SharedString, actions, div, prelude::*, px,
};

use rampant_keymap::card::{
    Line, Needs, after_leader, card_key, columns, dim_note, direct_groups, groups, strip_keys,
};

use crate::keymap::{Keymap, Leader};
use crate::style;
use crate::style::Typed as _;

actions!(
    prefix,
    [
        /// Arms the prefix.
        ArmPrefix,
    ]
);

pub use rampant_keymap::Cmd;
pub use rampant_keymap::card::Here;

/// Runs a [`Cmd`]: what prefix keys and direct shortcuts dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, gpui::Action)]
#[action(namespace = prefix, no_json)]
pub struct Run(pub Cmd);

/// The key context of the armed prefix's element.
pub const KEY_CONTEXT: &str = "Prefix";

/// Whether `keystroke` is the card's key, unbound, which opens the card.
pub fn asks_for_card(keymap: &Keymap, keystroke: &Keystroke) -> bool {
    rampant_keymap::card::asks_for_card(keymap, &crate::keymap::pressed(keystroke))
}

/// Binds the keys no binding may take from the armed prefix: `global` are
/// the keys bound outside every context, which the armed prefix unbinds so
/// they reach it as unknown keys and only disarm it. The prefix key and
/// the shortcuts are bound by [`crate::keymap::apply`].
pub fn bind_keys(global: &[&'static str], cx: &mut App) {
    cx.bind_keys(
        global
            .iter()
            .map(|key| KeyBinding::new(key, NoAction, Some(KEY_CONTEXT))),
    );
}

/// The prefix's state, kept by the window's shell.
pub struct Prefix {
    pub focus: FocusHandle,
    /// Armed, with what had focus before.
    armed: Option<Option<FocusHandle>>,
    /// Whether the armed prefix shows its card, as `?` asks.
    card: bool,
    /// Whether it isn't the prefix at all but the list of every key, which
    /// `show-keys` opens and which keeps the keyboard until it is closed.
    keys: bool,
    /// The first key of a sequence, pressed: the prefix waits for the key
    /// after it.
    leader: Option<Leader>,
    /// A key the prefix took and that is still down: its repeats are
    /// swallowed too, wherever focus went.
    pub held: Option<Held>,
    /// Where the card's keys are scrolled to.
    pub card_scroll: ScrollHandle,
}

/// A key the prefix took, as gpui named it, and the modifiers held with
/// it.
pub struct Held {
    key: String,
    modifiers: Modifiers,
}

impl Held {
    /// `key`, pressed with `modifiers`, as the window has them.
    pub fn new(key: &str, modifiers: Modifiers) -> Self {
        Self {
            key: key.to_owned(),
            modifiers,
        }
    }

    /// Whether `key` is this key.
    pub fn is(&self, key: &str) -> bool {
        self.key == key
    }

    /// Whether the modifiers changing to `modifiers` ends the hold. gpui
    /// names a key by what it types, so a Shift or Option let go of first
    /// renames its release (`!` comes up as `1`), and a ⌘ chord's release
    /// never comes: the key is let go of, as far as can be told.
    pub fn ended_by(&self, modifiers: Modifiers) -> bool {
        let m = (modifiers.shift, modifiers.alt, modifiers.platform);
        let held = &self.modifiers;
        m != (held.shift, held.alt, held.platform)
    }
}

impl Prefix {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            armed: None,
            card: false,
            keys: false,
            leader: None,
            held: None,
            card_scroll: ScrollHandle::new(),
        }
    }

    pub fn origin(&self) -> Option<&FocusHandle> {
        self.armed.as_ref()?.as_ref()
    }

    pub fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    pub fn arm(&mut self, origin: Option<FocusHandle>) {
        // The origin is never the prefix itself.
        let origin = origin.filter(|o| *o != self.focus);
        self.armed = Some(origin);
        self.card = false;
        self.keys = false;
        self.leader = None;
        // The card opens at its top.
        self.card_scroll.set_offset(gpui::Point::default());
    }

    /// Shows the list of every key, which takes the keyboard as the armed
    /// prefix does.
    pub fn open_keys(&mut self, origin: Option<FocusHandle>) {
        self.arm(origin);
        self.card = true;
        self.keys = true;
    }

    /// Whether the list of every key is open.
    pub fn viewing_keys(&self) -> bool {
        self.keys && self.is_armed()
    }

    /// Waits for the key after `leader`, the card closed.
    pub fn lead(&mut self, leader: Leader) {
        if self.is_armed() {
            self.card = false;
            self.leader = Some(leader);
        }
    }

    /// The first key of a sequence the armed prefix waits after.
    pub fn leader(&self) -> Option<&Leader> {
        self.leader.as_ref().filter(|_| self.is_armed())
    }

    /// Shows the card of every key; the prefix stays armed.
    pub fn show_card(&mut self) {
        self.card = self.is_armed();
    }

    /// Whether the armed prefix shows its card.
    pub fn card_open(&self) -> bool {
        self.card && self.is_armed()
    }

    /// Gives focus back to `origin` instead when it disarms, as when the
    /// view it was armed from went away.
    pub fn retarget(&mut self, origin: Option<FocusHandle>) {
        if let Some(armed) = &mut self.armed {
            *armed = origin;
        }
    }

    /// Disarms it, giving back what had focus before, if it was armed.
    pub fn disarm(&mut self) -> Option<Option<FocusHandle>> {
        self.card = false;
        self.keys = false;
        self.leader = None;
        self.armed.take()
    }
}

/// What the armed prefix is over, which sets what its strip offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// The panes: every key works, and `?` opens the card.
    Panes,
    /// A popup, where only the keys that act on it work; `shell` if it is
    /// the popup shell, which `p` hides.
    Popup { shell: bool },
}

/// The strip in the status bar's place while the prefix is armed: the
/// prefix, then on the right the keys that leave it. It takes no focus,
/// keeps to one line and is as tall as the status bar it covers. With
/// the card open it no longer offers `/`; after a sequence's first key it
/// names the keys that may follow.
pub fn strip(keymap: &Keymap, over: Over, card: bool, leader: Option<&Leader>) -> Div {
    let prefix = crate::keymap::prefix_label(keymap);
    if let Some(leader) = leader {
        return leader_strip(keymap, leader);
    }
    let send = |to: &str| {
        entry(
            strip_keys(&["send-prefix"], &[&prefix], keymap),
            format!("send {prefix} to the {to}").into(),
        )
    };
    let entries = match over {
        Over::Popup { shell } => vec![
            entry(
                strip_keys(&["toggle-popup"], &["p"], keymap),
                "hide the popup".into(),
            )
            .filter(|_| shell),
            send("popup"),
        ],
        Over::Panes => vec![
            card_key(keymap)
                .filter(|_| !card)
                .and_then(|k| entry(vec![k.into()], "all keys".into())),
            entry(
                strip_keys(&["command-palette"], &[":"], keymap),
                "commands".into(),
            ),
            send("pane"),
        ],
    };
    bar()
        .child(strip_cell(prefix))
        .child(div().flex_1().min_w_0())
        .children(entries.into_iter().flatten())
        .children(entry(vec!["esc".into()], "cancel".into()))
}

/// The strip after a sequence's first key: what it is, then each key that
/// may follow and what it does.
fn leader_strip(keymap: &Keymap, leader: &Leader) -> Div {
    let (title, entries, end) = after_leader(keymap, leader);
    bar()
        .child(strip_cell(title.into()))
        .child(div().flex_1().min_w_0())
        .children(
            entries
                .into_iter()
                .filter_map(|(keys, text)| entry(keys, text.into())),
        )
        .children(entry(vec!["esc".into()], end.into()))
}

/// A strip's entry: its keycaps, then what they do; `None` without keys.
fn entry(keys: Vec<String>, text: SharedString) -> Option<Div> {
    (!keys.is_empty()).then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(style::r(5.))
            .child(
                div()
                    .flex()
                    .gap(style::r(2.))
                    .children(keys.into_iter().map(|key| kbd(key.into()))),
            )
            .child(text)
    })
}

/// The strip's name for what is armed, in the accent.
fn strip_cell(text: SharedString) -> Div {
    div()
        .flex_none()
        .h(style::r(18.))
        .px(style::r(7.))
        .flex()
        .items_center()
        .rounded(style::radius::R4)
        .bg(style::accent())
        .text_color(style::on_accent())
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// A brief word in the status bar's place, as for a command that can't run.
pub fn hint(text: SharedString) -> Div {
    bar().child(div().text_color(style::text2()).child(text))
}

fn bar() -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(style::height::H26)
        .flex()
        .items_center()
        .gap(style::r(14.))
        .px(style::r(13.))
        .border_t_1()
        .border_color(style::border())
        .bg(style::panel2())
        .text_color(style::muted())
        .ty(style::ty::CAPTION)
        .whitespace_nowrap()
        .overflow_hidden()
        .child(rampant_ui::float::mark())
}

fn kbd(label: SharedString) -> Div {
    div()
        .min_w(style::r(16.))
        .h(style::r(16.))
        .px(style::r(4.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(style::radius::R4)
        .bg(style::wash())
        .text_color(style::text2())
        .ty(style::ty::MICRO)
        .font_weight(FontWeight::MEDIUM)
        .children(steps(&label))
}

/// A keycap's keys: one, or a sequence's, spaced apart within the cap.
fn steps(label: &str) -> impl Iterator<Item = Div> + use<> {
    let parts: Vec<SharedString> = label.split(' ').map(|p| p.to_owned().into()).collect();
    let spaced = parts.len() > 1;
    (parts.into_iter().enumerate()).map(move |(i, part)| {
        div()
            .when(spaced && i > 0, |d| d.ml(style::r(4.)))
            .child(part)
    })
}

/// The narrowest a column of the card gets, the widest, the room between
/// two, the most columns it has, and its padding at either side.
const COLUMN: f32 = 230.;
const WIDEST_COLUMN: f32 = 290.;
const COLUMN_GAP: f32 = 24.;
const MOST_COLUMNS: usize = 4;
const CARD_PAD: f32 = 16.;

/// How wide the card is given `room`, at `rem_size`, and how many columns
/// of groups it has: as many as fit, up to [`MOST_COLUMNS`], none wider
/// than [`WIDEST_COLUMN`].
pub fn card_size(room: Pixels, rem_size: Pixels) -> (Pixels, usize) {
    let column = style::r(COLUMN).to_pixels(rem_size);
    let widest = style::r(WIDEST_COLUMN).to_pixels(rem_size);
    let gap = style::r(COLUMN_GAP).to_pixels(rem_size);
    let pad = style::r(CARD_PAD).to_pixels(rem_size) * 2.;
    let inner = (room - pad).max(px(0.));
    let fit = ((inner + gap) / (column + gap)).floor();
    // Truncation is intended: `fit` is a small whole number.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (fit.max(1.) as usize).min(MOST_COLUMNS);
    #[allow(clippy::cast_precision_loss)]
    let most = widest * n as f32 + gap * (n - 1) as f32 + pad;
    (room.min(most), n)
}

/// A part of the card: what it is, if it says, and its groups.
struct Band {
    title: Option<Div>,
    groups: Vec<(&'static str, Vec<Line>)>,
}

/// The card `?` opens over the panes: every key of the prefix, grouped,
/// the groups flowing into `n` columns, headed with where they act. Keys
/// that do nothing `here` are dimmed, and its foot says why. Its keys
/// scroll when the card is given less height than they need.
pub fn card(
    keymap: &Keymap,
    popups: &BTreeMap<String, rampant_config::Popup>,
    here: &Here,
    n: usize,
    scroll: &ScrollHandle,
    cx: &gpui::App,
) -> Div {
    card_of(
        here.heading(&crate::keymap::prefix_label(keymap)),
        vec![Band {
            title: None,
            groups: groups(keymap, popups, here),
        }],
        n,
        scroll,
        cx,
    )
}

/// The card `show-keys` opens: the keys that run without the prefix,
/// grouped, then, when there is a prefix, its keys, under a title that
/// names it.
pub fn keys_card(
    keymap: &Keymap,
    popups: &BTreeMap<String, rampant_config::Popup>,
    here: &Here,
    n: usize,
    scroll: &ScrollHandle,
    cx: &gpui::App,
) -> Div {
    let prefix = crate::keymap::prefix_label(keymap);
    let prefixed = groups(keymap, popups, here);
    let mut bands = vec![Band {
        title: (!prefixed.is_empty()).then(|| band_title("Shortcuts", None, cx)),
        groups: direct_groups(keymap, popups, here),
    }];
    if !prefixed.is_empty() {
        bands.push(Band {
            title: Some(band_title(
                "Prefix keys",
                Some(format!(
                    "tmux style: press {prefix}, release it, then a key"
                )),
                cx,
            )),
            groups: prefixed,
        });
    }
    bands.retain(|band| !band.groups.is_empty());
    card_of(here.heading("Keys"), bands, n, scroll, cx)
}

/// A band's title, and a muted note after it if it has one.
fn band_title(text: &'static str, note: Option<String>, cx: &gpui::App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(style::r(8.))
        .child(
            div()
                .text_color(style::text())
                .font_weight(FontWeight::MEDIUM)
                .child(text),
        )
        .children(note.map(|note| {
            div()
                .min_w_0()
                .ty_beside(style::ty::CAPTION, CARD, cx)
                .text_color(style::muted())
                .child(note)
        }))
}

fn card_of(
    heading: String,
    bands: Vec<Band>,
    n: usize,
    scroll: &ScrollHandle,
    cx: &gpui::App,
) -> Div {
    let needs: Vec<Needs> = (bands.iter())
        .flat_map(|band| &band.groups)
        .flat_map(|(_, lines)| lines)
        .filter_map(|line| line.dim)
        .collect();
    let note = dim_note(&needs);
    let bands = bands.into_iter().enumerate().map(|(i, band)| {
        let heights: Vec<usize> = (band.groups.iter())
            .map(|(_, lines)| {
                1 + lines
                    .iter()
                    .map(|l| 1 + usize::from(!l.also.is_empty()))
                    .sum::<usize>()
            })
            .collect();
        let ranges = columns(&heights, n);
        let mut groups = band.groups.into_iter();
        let cols = (0..n.max(1)).map(|c| {
            let take = ranges.get(c).map_or(0, ExactSizeIterator::len);
            div().flex_1().min_w_0().flex().flex_col().children(
                groups
                    .by_ref()
                    .take(take)
                    .map(|(name, lines)| group(name, lines, cx)),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(style::r(8.))
            .when(i > 0, |d| {
                d.mt(style::r(6.))
                    .pt(style::r(12.))
                    .border_t_1()
                    .border_color(style::border())
            })
            .children(band.title)
            .child(div().flex().gap(style::r(COLUMN_GAP)).children(cols))
    });
    div()
        .flex()
        .flex_col()
        .gap(style::r(8.))
        .pt(style::r(10.))
        .px(style::r(CARD_PAD))
        .pb(style::r(10.))
        .bg(style::panel())
        .border_1()
        .border_color(style::edge())
        .rounded(style::radius::R10)
        .overflow_hidden()
        .shadow(crate::style::modal_shadow())
        .text_color(style::text2())
        .ty(CARD)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(style::r(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(style::text())
                        .font_weight(FontWeight::MEDIUM)
                        .child(heading),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(style::r(5.))
                        .ty(style::ty::CAPTION)
                        .text_color(style::muted())
                        .child(card_kbd("esc".into()))
                        .child("close"),
                ),
        )
        .child(
            div()
                .id("prefix-card-keys")
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .flex()
                .flex_col()
                .children(bands)
                .child(rampant_ui::scroll_edges::scroll_edges(
                    "prefix-edges",
                    scroll,
                )),
        )
        .children(note.map(|note| {
            div()
                .flex_none()
                .ty(style::ty::CAPTION)
                .text_color(style::muted())
                .child(note)
        }))
}

/// A group: its name, then its lines.
fn group(name: &str, lines: Vec<Line>, cx: &gpui::App) -> Div {
    div()
        .pb(style::r(10.))
        .flex()
        .flex_col()
        .child(
            div()
                .pt(style::r(2.))
                .pb(style::r(3.))
                .text_color(style::faint())
                .ty(style::ty::MICRO)
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_uppercase()),
        )
        .children(lines.into_iter().map(|line| line_view(line, cx)))
}

/// A line: what it does, wrapping, with any more keys for it under that,
/// and its keycaps at the right. A dimmed line's keys do nothing here.
fn line_view(line: Line, cx: &gpui::App) -> Div {
    // Tops aligned, so a text that wraps keeps its arguments on its first
    // line: they take its line height to share its baseline.
    let args = line.args.map(|args| {
        div()
            .min_w_0()
            .ty_beside(style::ty::CAPTION.mono(), CARD, cx)
            .line_height(CARD.line)
            .text_color(style::muted())
            .child(args)
    });
    let also = (!line.also.is_empty()).then(|| {
        let keys: Vec<&str> = line.also.iter().map(|k| &**k).collect();
        div()
            .ty(style::ty::CAPTION)
            .text_color(style::faint())
            .child(format!("also {}", keys.join("  ")))
    });
    div()
        .min_h(style::r(LINE))
        .py(style::r(2.))
        .flex()
        .items_start()
        .gap(style::r(12.))
        .when(line.dim.is_some(), |d| d.opacity(0.4))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap_x(style::r(5.))
                        .child(div().min_w_0().child(line.text))
                        .children(args),
                )
                .children(also),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .when(
                    cfg!(not(target_os = "macos")) && line.keys.iter().any(|k| k.len() > 8),
                    |d| d.flex_col(),
                )
                .gap(style::r(3.))
                .children(line.keys.into_iter().map(|key| card_kbd(key.into()))),
        )
}

/// A line of the card is at least this tall.
const LINE: f32 = 22.;

/// The text role of the card's lines.
const CARD: style::ty::Type = style::ty::LABEL;

fn card_kbd(label: SharedString) -> Div {
    div()
        .min_w(style::r(18.))
        .h(style::r(18.))
        .px(style::r(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(style::radius::R4)
        .bg(style::wash())
        .text_color(style::text())
        .ty(style::ty::CAPTION)
        .children(steps(&label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    use crate::keymap::{Step, pressed};
    use rampant_protocol::layout::{Axis, Direction};

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    /// What `key` does after the prefix, or after `leader`.
    fn step(keymap: &Keymap, leader: Option<&Leader>, key: &Keystroke) -> Step {
        keymap.step(leader, &pressed(key))
    }

    /// A key as macOS reports it: shifted symbols lose their shift, a
    /// shifted letter keeps it, a Ctrl chord types nothing.
    fn typed(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    const fn split(agent: bool, axis: Axis) -> Cmd {
        Cmd::Split { agent, axis }
    }

    /// The keymap of a config file.
    fn configured(yaml: &str) -> Keymap {
        let parsed = rampant_config::parse(yaml, "", std::path::Path::new("/"));
        let config = parsed.config.unwrap();
        Keymap::new(&rampant_protocol::Interaction {
            keys: config.keys,
            ..Default::default()
        })
    }

    #[test]
    fn the_keys_list_takes_the_keyboard_until_it_is_closed() {
        let mut prefix = Prefix::new(gpui::TestAppContext::single().update(|cx| cx.focus_handle()));
        prefix.open_keys(None);
        assert!(prefix.viewing_keys() && prefix.card_open());
        prefix.disarm();
        assert!(!prefix.viewing_keys() && !prefix.is_armed());
        prefix.arm(None);
        assert!(!prefix.viewing_keys(), "an armed prefix is not the list");
    }

    #[test]
    fn question_mark_opens_the_card_and_keeps_the_prefix_armed() {
        let keymap = Keymap::default();
        let slash = typed("/", Modifiers::none(), Some("/"));
        let question = typed("/", Modifiers::shift(), Some("?"));
        assert!(asks_for_card(&keymap, &question));
        assert!(!asks_for_card(&keymap, &slash), "/ is left free");
        assert!(!asks_for_card(&keymap, &ks("x")));
        assert_eq!(card_key(&keymap), Some("?"));
        // A binding wins, and the strip offers no key for the card.
        let keymap = configured("keys:\n  prefix:\n    '?': toggle-zoom\n");
        assert!(!asks_for_card(&keymap, &question));
        assert_eq!(card_key(&keymap), None);

        let mut prefix = Prefix::new(gpui::TestAppContext::single().update(|cx| cx.focus_handle()));
        prefix.show_card();
        assert!(!prefix.card_open(), "only an armed prefix shows it");
        prefix.arm(None);
        prefix.show_card();
        assert!(prefix.is_armed() && prefix.card_open());
        // A sequence's first key closes it.
        prefix.lead(Leader {
            key: "a".into(),
            sticky: false,
        });
        assert!(!prefix.card_open() && prefix.leader().is_some());
        prefix.disarm();
        assert!(!prefix.card_open() && prefix.leader().is_none());
        prefix.arm(None);
        assert!(!prefix.card_open(), "arming again starts without it");
        prefix.lead(Leader {
            key: "r".into(),
            sticky: true,
        });
        prefix.arm(None);
        assert!(prefix.leader().is_none(), "nor waits after a key");
    }

    #[test]
    fn groups_flow_into_columns_that_fit() {
        let rem = px(16.);
        // Padding 32, columns 230 wide at least and 290 at most, 24 apart.
        assert_eq!(card_size(px(100.), rem), (px(100.), 1));
        assert_eq!(card_size(px(515.), rem), (px(322.), 1));
        assert_eq!(card_size(px(516.), rem), (px(516.), 2));
        assert_eq!(card_size(px(1000.), rem), (px(950.), 3));
        assert_eq!(card_size(px(3000.), rem), (px(1264.), 4));
        let heights = [10, 10, 8, 7];
        assert_eq!(columns(&heights, 8), [0..1, 1..2, 2..3, 3..4]);
        assert_eq!(columns(&heights, 2), [0..2, 2..4]);
        assert_eq!(columns(&heights, 3), [0..1, 1..2, 2..4]);
        assert_eq!(columns(&heights, 1), vec![0..4]);
    }

    #[test]
    fn a_held_key_ends_when_its_modifiers_change() {
        let shift = Modifiers::shift();
        let none = Modifiers::default();
        // Shift+1 arrives as `!`; with Shift let go of first, `1` comes up.
        assert!(Held::new("!", shift).ended_by(none));
        // ⌘K's release never comes; letting go of ⌘ ends it.
        assert!(Held::new("k", Modifiers::command()).ended_by(none));
        assert!(Held::new("π", Modifiers::alt()).ended_by(none));
        // Control is no part of a key's name.
        assert!(!Held::new("p", none).ended_by(Modifiers::control()));
        assert!(!Held::new("!", shift).ended_by(shift));
    }

    #[test]
    fn keys_run_their_commands() {
        use Cmd::*;
        use Direction::*;
        let keymap = Keymap::default();
        let none = Modifiers::none();
        let ctrl = Modifiers::control();
        let cases = [
            (typed("c", none, Some("c")), NewShellTab),
            (typed("i", ctrl, None), NewShellIn),
            (typed("v", none, Some("v")), split(false, Axis::LeftRight)),
            (typed("%", none, Some("%")), split(false, Axis::LeftRight)),
            (typed("s", none, Some("s")), split(false, Axis::TopBottom)),
            (typed("\"", none, Some("\"")), split(false, Axis::TopBottom)),
            (typed("n", none, Some("n")), StepTab { forward: true }),
            (typed("b", none, Some("b")), StepTab { forward: false }),
            (typed("1", none, Some("1")), Tab(1)),
            (typed("9", none, Some("9")), Tab(9)),
            (typed("tab", none, Some("\t")), LastTab),
            (typed("w", none, Some("w")), ChooseWindow),
            (typed(",", none, Some(",")), RenameTab),
            (typed("q", none, Some("q")), CloseTab),
            (typed("&", none, Some("&")), CloseTab),
            (typed("x", none, Some("x")), ClosePane),
            (typed("(", none, Some("(")), StepLine { forward: false }),
            (typed(")", none, Some(")")), StepLine { forward: true }),
            (typed("h", none, Some("h")), Focus(Left)),
            (typed("j", none, Some("j")), Focus(Down)),
            (typed("k", none, Some("k")), Focus(Up)),
            (typed("l", none, Some("l")), Focus(Right)),
            (typed("left", none, None), Focus(Left)),
            (typed("down", none, None), Focus(Down)),
            (typed("up", none, None), Focus(Up)),
            (typed("right", none, None), Focus(Right)),
            (typed("o", none, Some("o")), Cycle { forward: true }),
            (typed("z", none, Some("z")), ToggleZoom),
            (typed("{", none, Some("{")), SwapCycle { forward: false }),
            (typed("}", none, Some("}")), SwapCycle { forward: true }),
            (typed("p", none, Some("p")), TogglePopup),
            (ks(rampant_config::DEFAULT_PREFIX_KEY), SendPrefix),
            (typed("space", none, Some(" ")), NextAttention),
            (typed("$", none, Some("$")), RenameSession),
            (typed("4", Modifiers::shift(), Some("$")), RenameSession),
            (typed("a", ctrl, None), ArchiveSession),
            (typed("d", none, Some("d")), ToggleChanges),
            (typed("e", none, Some("e")), OpenInEditor),
            (typed("f", none, Some("f")), OpenFile),
            (typed("/", none, Some("/")), SearchFiles),
            (typed(":", none, Some(":")), CommandPalette),
            // A symbol typed with a modifier on another layout matches
            // by what it types.
            (
                typed("5", Modifiers::shift(), Some("%")),
                split(false, Axis::LeftRight),
            ),
            (
                typed("]", Modifiers::shift(), Some("}")),
                SwapCycle { forward: true },
            ),
        ];
        for (key, cmd) in cases {
            assert_eq!(step(&keymap, None, &key), Step::Run(cmd), "{key:?}");
        }
        assert_eq!(step(&keymap, None, &ks("ctrl-p")), Step::Run(SwitchProfile));
        assert_eq!(step(&keymap, None, &ks("ctrl-o")), Step::Run(ToggleFocus));
        assert_eq!(
            step(&keymap, None, &ks("ctrl-e")),
            Step::Run(MaximiseChanges)
        );
        assert_eq!(
            step(&keymap, None, &ks("ctrl-x")),
            Step::Run(RemoveWorktree)
        );
        assert_eq!(
            step(&keymap, None, &ks("ctrl-w")),
            Step::Run(CleanUpWorktrees)
        );
        assert_eq!(
            step(&keymap, None, &ks("ctrl-m")),
            Step::Run(MergeAndRemoveWorktree)
        );
    }

    #[test]
    fn a_sequences_first_key_waits_for_the_next() {
        use Cmd::*;
        use Direction::*;
        let keymap = Keymap::default();
        let lead = |key: &'static str| match step(&keymap, None, &ks(key)) {
            Step::Leader(leader) => leader,
            other => panic!("{key} is {other:?}"),
        };
        let a = lead("a");
        assert!(!a.sticky);
        let after = |leader: &Leader, key| step(&keymap, Some(leader), &ks(key));
        assert_eq!(after(&a, "c"), Step::Run(NewAgentTab));
        assert_eq!(after(&a, "a"), Step::Run(NewAgentTab));
        assert_eq!(after(&a, "i"), Step::Run(NewAgentIn));
        assert_eq!(after(&a, "v"), Step::Run(split(true, Axis::LeftRight)));
        assert_eq!(after(&a, "s"), Step::Run(split(true, Axis::TopBottom)));
        assert_eq!(after(&a, "n"), Step::Run(NewWorktree));
        assert_eq!(after(&a, "x"), Step::None);
        // r and m stay on: everything after them repeats.
        let r = lead("r");
        assert!(r.sticky);
        assert_eq!(after(&r, "h"), Step::Run(Resize(Left)));
        assert_eq!(after(&r, "j"), Step::Run(Resize(Down)));
        assert_eq!(after(&r, "up"), Step::Run(Resize(Up)));
        assert_eq!(after(&r, "l"), Step::Run(Resize(Right)));
        assert_eq!(after(&r, "r"), Step::None);
        let m = lead("m");
        assert!(m.sticky);
        assert_eq!(after(&m, "h"), Step::Run(Swap(Left)));
        assert_eq!(after(&m, "n"), Step::Run(SwapCycle { forward: true }));
        assert_eq!(after(&m, "b"), Step::Run(SwapCycle { forward: false }));
    }

    #[test]
    fn other_keys_run_nothing() {
        for key in [
            "shift-p",
            "escape",
            "0",
            "shift-tab",
            "shift-c",
            "shift-x",
            "cmd-c",
            "ctrl-c",
            "alt-h",
            "enter",
        ] {
            assert_eq!(
                step(&Keymap::default(), None, &ks(key)),
                Step::None,
                "{key}"
            );
        }
    }
}
