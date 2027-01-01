//! The list of every key, which `show-keys` opens: the card's groups of
//! the keys after the prefix, then those of the keys without it, as the
//! keymap has them now, searchable as the palette is. The card itself
//! (`?` after the prefix) is [`crate::card`].

use std::collections::BTreeMap;

use rampant_keymap::card::{self, Here};
use rampant_keymap::{Cmd, Keymap};
use rampant_model::config::Popup;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct Keys {
    list: FuzzyList<()>,
}

impl Keys {
    pub fn new(keymap: &Keymap, popups: &BTreeMap<String, Popup>) -> Self {
        let prefix = keymap.prefix_label();
        let here = Here::default();
        let mut entries = Vec::new();
        let mut add = |group: String, line: card::Line, lead: &str| {
            let keys: Vec<String> = (line.keys.iter().chain(&line.also))
                .map(|k| match lead {
                    "" => k.clone(),
                    lead => format!("{lead} {k}"),
                })
                .collect();
            let detail = line.args.clone().unwrap_or_default();
            entries.push(
                Entry::new((), line.text)
                    .detail(detail)
                    .group(group)
                    .keys(keys),
            );
        };
        for (name, lines) in card::groups(keymap, popups, &here) {
            for line in lines {
                add(format!("{prefix} · {name}"), line, &prefix);
            }
        }
        for line in crate::card::extra_lines(keymap) {
            add(format!("{prefix} · More"), line, &prefix);
        }
        for (name, lines) in card::direct_groups(keymap, popups, &here) {
            for line in lines {
                add(format!("Without {prefix} · {name}"), line, "");
            }
        }
        let mut list = FuzzyList::new("› ", "Find a key…");
        list.set_entries(entries);
        list.status = Some(format!(
            "{prefix} ? shows the card · the palette runs any command"
        ));
        Self { list }
    }
}

impl View for Keys {
    fn title(&self, _: &Ctx) -> String {
        "Keys".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.styles, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel | Outcome::Chose => out.ui(Ui::Close),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }

    fn command(&mut self, _: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        if cmd == Cmd::ShowKeys {
            out.ui(Ui::Close);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::list::tests::type_in;

    #[test]
    fn it_lists_the_prefix_s_keys_and_the_direct_ones() {
        let keymap = Keymap::default();
        let mut keys = Keys::new(&keymap, &BTreeMap::new());
        let prefix = keymap.prefix_label();
        let groups: Vec<&str> = (keys.list.entries().iter())
            .filter_map(|e| e.group.as_deref())
            .collect();
        assert!(groups.contains(&format!("{prefix} · Panes").as_str()));
        assert!(groups.contains(&format!("{prefix} · More").as_str()));
        assert!(
            groups.iter().any(|g| g.starts_with("Without")),
            "{groups:?}"
        );
        type_in(&mut keys.list, "commands");
        assert!(keys.list.len() >= 2);
        let found = (keys.list.entries().iter())
            .find(|e| e.text == "commands…")
            .unwrap();
        assert_eq!(found.keys, [format!("{prefix} :")]);
    }
}
