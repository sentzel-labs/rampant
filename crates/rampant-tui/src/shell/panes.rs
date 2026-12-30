//! The views of the panes the shown tab has, one per agent or shell it
//! shows, each from [`views::open`]: kept by what they show, so a pane
//! that moves in its tab keeps its view, and let go of with their topics
//! once no pane shows them.

use std::collections::HashMap;

use rampant_protocol::Topic;
use rampant_view::workspace::Selection;

use crate::sidebar::Item;
use crate::sync::Sync;
use crate::views::{self, Out, View};

pub struct Pane {
    pub view: Box<dyn View>,
    topics: Vec<Topic>,
}

#[derive(Default)]
pub struct Panes {
    map: HashMap<Selection, Pane>,
}

impl Panes {
    pub fn get(&self, selection: Selection) -> Option<&dyn View> {
        self.map.get(&selection).map(|p| p.view.as_ref())
    }

    pub fn get_mut(&mut self, selection: Selection) -> Option<&mut Box<dyn View>> {
        self.map.get_mut(&selection).map(|p| &mut p.view)
    }

    pub fn views_mut(&mut self) -> impl Iterator<Item = &mut Box<dyn View>> {
        self.map.values_mut().map(|p| &mut p.view)
    }

    /// Each pane's view, with what it shows.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Selection, &mut Box<dyn View>)> {
        self.map.iter_mut().map(|(s, p)| (*s, &mut p.view))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Takes `view`, which holds `topics`, as the pane for `selection`.
    pub fn adopt(&mut self, selection: Selection, view: Box<dyn View>, topics: Vec<Topic>) {
        self.map.insert(selection, Pane { view, topics });
    }

    /// Opens a view for each of `wanted` that has none, holding its topics,
    /// and lets go of the views, and their topics, of the rest.
    /// Returns the panes it opened, for their views to hear they are.
    pub fn sync(&mut self, wanted: &[Selection], sync: &mut Sync, out: &mut Out) -> Vec<Selection> {
        let mut opened = Vec::new();
        let gone: Vec<Selection> = (self.map.keys())
            .filter(|s| !wanted.contains(s))
            .copied()
            .collect();
        for selection in gone {
            let pane = self.map.remove(&selection).expect("listed");
            for topic in &pane.topics {
                out.effects.extend(sync.release(topic));
            }
        }
        for selection in wanted {
            if self.map.contains_key(selection) {
                continue;
            }
            let view = views::open(&Item::from(*selection));
            let topics = view.topics();
            for topic in &topics {
                out.effects.extend(sync.hold(topic.clone()));
            }
            self.map.insert(*selection, Pane { view, topics });
            opened.push(*selection);
        }
        opened
    }
}
