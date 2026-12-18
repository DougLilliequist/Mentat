//! Levels of files out of their folders, each with one kind of cord. Emitters and their listeners (`EVENTS`), from the file
//! that emits down to the ones that listen; and the web (`APIS`): outside services down to the files that call them, and
//! routes down to the files that request them. The filter at the top goes there; "All", U or Esc go back.
//! Each file is a device at `<level>/<path with ∕>`, so the scene and the tree work on it as on any folder.

use super::*;
use crate::lang::Facts;

/// The levels' own names, which no folder can have.
pub const EVENTS: &str = "\u{1}events";
pub const APIS: &str = "\u{1}api";
/// Starts the name of a service's device, where a file's name would be.
const SERVICE: char = '\u{2}';
use crate::calls::SLASH;

/// A level of files out of their folders.
pub fn apart(level: &str) -> bool {
    level == EVENTS || level == APIS
}

pub fn device_in(level: &str, file: &str) -> String {
    format!("{level}/{}", file.replace('/', &SLASH.to_string()))
}

pub fn service(name: &str) -> String {
    format!("{APIS}/{SERVICE}{name}")
}

/// The outside service a device on the API level stands for.
pub fn service_of(id: &str) -> Option<&str> {
    id.strip_prefix(APIS)?.strip_prefix('/')?.strip_prefix(SERVICE)
}

fn rest(id: &str) -> Option<&str> {
    id.strip_prefix(EVENTS).or_else(|| id.strip_prefix(APIS))?.strip_prefix('/')
}

/// The file behind a device on the level.
pub fn file_of(id: &str) -> Option<String> {
    rest(id).filter(|r| !r.starts_with(SERVICE)).map(|f| f.replace(SLASH, "/"))
}

/// The file's name, a part of the device's id; or the service's.
pub fn name_of(id: &str) -> Option<&str> {
    service_of(id).or_else(|| rest(id)?.rsplit(SLASH).next())
}

/// What a level apart shows: its one kind of cord, and the files that belong there without one.
fn own(level: &str) -> (Wire, fn(&Facts) -> bool) {
    match level {
        APIS => (Wire::Api, Facts::speaks),
        _ => (Wire::Event, Facts::emits_any),
    }
}

/// The files on a level apart: the ends of its cords, and the ones its kind keeps anyway (who emits; who speaks HTTP).
pub fn ends<'a>(g: &'a Graph, level: &str) -> BTreeSet<&'a str> {
    let (wire, keep) = own(level);
    let wired = g.edges.keys().filter(|k| k.2 == wire).flat_map(|k| [k.0.as_str(), k.1.as_str()]);
    let mut ends: BTreeSet<&str> = wired.filter(|p| g.nodes.contains_key(*p)).collect();
    ends.extend(g.nodes.iter().filter(|n| keep(&n.1.facts)).map(|n| n.0.as_str()));
    ends
}

/// A level apart: its files out of their folders, its cords alone. On the API level, a device for each outside service
/// too, above the files that call it, with a port for each way it is called.
pub fn level_of(g: &Graph, level: &str) -> Graph {
    let (wire, _) = own(level);
    let mut out = Graph::default();
    for f in ends(g, level) {
        out.nodes.insert(device_in(level, f), g.nodes[f].clone());
    }
    for (k, e) in g.edges.iter().filter(|e| e.0.2 == wire) {
        out.edges.insert((device_in(level, &k.0), device_in(level, &k.1), wire), e.clone());
    }
    if level == APIS {
        for (name, files) in g.services() {
            let mut ways: Vec<String> = files.iter().flat_map(|f| f.1.iter().cloned()).collect();
            ways.sort();
            ways.dedup();
            let lines = ways.iter().map(|w| crate::lang::Line::plain(w)).collect();
            let facts = Facts { lines, exports: ways, ..Facts::empty(Lang::Service) };
            out.nodes.insert(service(name), crate::resolve::NodeInfo { facts: Arc::new(facts), problems: vec![], loose: vec![] });
            for (file, how) in files {
                out.wire(&service(name), &device_in(APIS, file), Wire::Api, how);
            }
        }
    }
    out
}

impl App {
    /// A device's file as people know it: its own path, also out of its folder; a service by its name.
    pub(super) fn real(&self, id: &str) -> String {
        file_of(id).or_else(|| service_of(id).map(String::from)).unwrap_or_else(|| id.to_string())
    }

    /// The filter at the top as it shows: the one of the level apart, whatever was picked elsewhere.
    pub(super) fn filter(&self) -> Filter {
        Filter::of_level(&self.level).unwrap_or(self.filter)
    }

    /// The filter at the top. Emitters and API are levels of their own; Errors lights what it picks where you are.
    pub(super) fn choose_filter(&mut self, f: Filter, view: Rect, now: f64) {
        (self.selected, self.open) = (None, None);
        self.pointed.clear();
        if let Some(level) = f.level().filter(|l| self.has_level(l)) {
            self.goto(level, view, now);
            return;
        }
        if apart(&self.level) {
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
