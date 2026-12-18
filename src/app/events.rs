//! Emitters and their listeners, out of their folders: a level of their own, where every cord is an event, from the
//! file that emits down to the ones that listen. "Emitters" at the top goes there; "All", U or Esc go back.
//! Each file is a device at `EVENTS/<path with ∕>`, so the scene and the tree work on it as on any folder.

use super::*;

/// The level's own name, which no folder can have.
pub const EVENTS: &str = "\u{1}events";
const SLASH: char = '\u{2215}';

pub fn device(file: &str) -> String {
    format!("{EVENTS}/{}", file.replace('/', &SLASH.to_string()))
}

/// The file behind a device on the level.
pub fn file_of(id: &str) -> Option<String> {
    id.strip_prefix(EVENTS)?.strip_prefix('/').map(|f| f.replace(SLASH, "/"))
}

/// The file's name, a part of the device's id.
pub fn name_of(id: &str) -> Option<&str> {
    id.strip_prefix(EVENTS)?.rsplit(SLASH).next()
}

/// The files that emit, and those an event wires to one, with only those wires.
pub fn level(g: &Graph) -> Graph {
    let mut ends: BTreeSet<&str> = g.edges.keys().filter(|k| k.2 == Wire::Event).flat_map(|k| [k.0.as_str(), k.1.as_str()]).collect();
    ends.extend(g.nodes.iter().filter(|n| !n.1.facts.emits.is_empty() || n.1.facts.posts).map(|n| n.0.as_str()));
    let mut out = Graph::default();
    for f in ends {
        if let Some(n) = g.nodes.get(f) {
            out.nodes.insert(device(f), n.clone());
        }
    }
    for (k, e) in g.edges.iter().filter(|e| e.0.2 == Wire::Event) {
        out.edges.insert((device(&k.0), device(&k.1), Wire::Event), e.clone());
    }
    out
}

impl App {
    /// A device's file as people know it: its own path, also on the events level.
    pub(super) fn real(&self, id: &str) -> String {
        file_of(id).unwrap_or_else(|| id.to_string())
    }

    pub(super) fn has_events(&self) -> bool {
        self.graph.edges.keys().any(|k| k.2 == Wire::Event) || self.graph.nodes.values().any(|n| !n.facts.emits.is_empty() || n.facts.posts)
    }

    /// The filter at the top. Emitters is a level of its own; the others light what they pick where you are.
    pub(super) fn choose_filter(&mut self, f: Filter, view: Rect, now: f64) {
        (self.selected, self.open) = (None, None);
        self.pointed.clear();
        if f == Filter::Emitters && self.has_events() {
            self.goto(EVENTS, view, now);
            return;
        }
        if self.level == EVENTS {
            let back = self.events_from.clone();
            self.goto(&back, view, now);
        }
        self.filter = f;
        if f != Filter::All && self.lit(None).is_none_or(|l| l.is_empty()) {
            // None of them are on this level, and the top one leads to all of them.
            self.goto("", view, now);
        }
        let ids: Vec<usize> = match (f, self.lit(None)) {
            (Filter::All, _) | (_, None) => vec![],
            (_, Some(s)) => s.into_iter().filter(|&i| self.scene.nodes[i].alive()).collect(),
        };
        if ids.is_empty() {
            self.fit_all(view);
        } else {
            self.fly = Some(self.frame_nodes(&ids, view));
            self.fitted = false;
        }
    }
}
