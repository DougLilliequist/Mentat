//! What is on the patch and how it moves: the devices and cords of one
//! level, each with its birth, its death and where it is heading.

use crate::lang::{Facts, Problem};
use crate::layout::{GRID, Place, free_spot, layout};
use crate::link::Planned;
use crate::resolve::{EdgeInfo, Graph, Wire, ancestors, parent};
use crate::route::{Net, Way, around, merging, route};
use crate::tree::{Tree, within};
use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub const WIDTH: f32 = 200.0;
pub const HEAD: f32 = 22.0;
/// Code inside a device: font size and line height, world units.
pub const FONT: f32 = 3.2;
pub const LINE: f32 = 4.4;
pub const BODY_PAD: f32 = 5.0;
const MAX_PORTS: usize = 14;

pub const GROW: f64 = 0.8;
pub const WRITE: f64 = 0.7;
pub const SHRINK: f64 = 0.35;

/// The portfolio's --theme-ease, near enough.
pub fn ease_out_expo(t: f64) -> f32 {
    if t >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-10.0 * t.max(0.0) as f32) }
}

/// Code files shown as tiles inside a folder's device: per row, and each one's pitch.
pub const TILES: usize = 16;
pub const TILE: Vec2 = vec2(11.4, 9.4);

#[derive(Clone, Copy, PartialEq)]
pub enum Tile {
    /// Alternates per subfolder.
    Plain(bool),
    Emitter,
    Broken,
    Ghost,
}

#[derive(Default)]
pub struct Folder {
    pub files: usize,
    pub tiles: Vec<Tile>,
}

pub struct Node {
    /// See `Scene::index`.
    pub id: String,
    pub place: Place,
    pub folder: Option<Folder>,
    pub rect: Rect,
    pub target: Rect,
    /// Its place in the layout, which it only leaves while it's open.
    pub home: Rect,
    pub born: f64,
    pub dying: Option<f64>,
    /// Last edit.
    pub touched: f64,
    /// Planned, with the agent's note, and not on disk yet.
    pub ghost: Option<String>,
    pub facts: Option<Arc<Facts>>,
    pub problems: Vec<Problem>,
    pub loose: usize,
    pub inlets: Vec<bool>,
    pub outlets: Vec<bool>,
    /// 1 when in focus, towards 0 when something else is.
    pub lit: f32,
    pub scroll: Vec2,
}

impl Node {
    fn new(id: &str, target: Rect) -> Self {
        Node {
            id: id.into(),
            place: Place::Inside,
            folder: None,
            rect: target,
            target,
            home: target,
            born: f64::MAX,
            dying: None,
            touched: f64::MIN,
            ghost: None,
            facts: None,
            problems: vec![],
            loose: 0,
            inlets: vec![],
            outlets: vec![],
            lit: 1.0,
            scroll: Vec2::ZERO,
        }
    }

    /// The path without a folder's closing slash.
    pub fn path(&self) -> &str {
        self.id.trim_end_matches('/')
    }

    pub fn alive(&self) -> bool {
        self.dying.is_none()
    }

    pub fn gone(&self, now: f64) -> bool {
        self.dying.is_some_and(|d| now > d + SHRINK)
    }

    pub fn scale(&self, now: f64) -> f32 {
        let grow = ease_out_expo((now - self.born) / GROW);
        match self.dying {
            Some(d) => grow * (1.0 - ease_out_expo((now - d) / SHRINK)),
            None => grow,
        }
    }

    pub fn drawn(&self, now: f64) -> Rect {
        Rect::from_center_size(self.rect.center(), self.rect.size() * self.scale(now))
    }

    pub fn is_emitter(&self) -> bool {
        self.outlets.iter().any(|e| *e)
    }
}

pub struct Cord {
    pub from: usize,
    pub to: usize,
    pub kind: Wire,
    pub planned: bool,
    pub broken: bool,
    /// File-to-file wires it stands for.
    pub count: usize,
    /// Port position along the device, 0..1.
    pub out_at: f32,
    pub in_at: f32,
    /// Its route when cords are straight: now, and where it is heading.
    pub way: (Way, Way),
    /// It shares its line with others near the inlet, not near the outlet.
    pub merges: bool,
    pub born: f64,
    pub dying: Option<f64>,
    pub lit: f32,
    /// How much it flows, 0..1, and how far its stripes have moved.
    pub flow: f32,
    pub moved: f32,
    /// The files it leads into, when its end is a folder that holds more.
    pub users: Vec<String>,
}

/// Where someone put the devices of a level, by id.
pub type Spots = BTreeMap<String, Pos2>;

#[derive(Default)]
pub struct Scene {
    /// Goes up with every `sync`.
    pub version: u64,
    /// Slots are never reused for another device, so cords can hold indices.
    pub nodes: Vec<Node>,
    /// Device id: a file's path, or a folder's with a `/` at the end. Two, when it stands below the level.
    pub index: HashMap<String, usize>,
    /// Every file any device here stands for.
    pub stands: HashMap<String, usize>,
    pub cords: BTreeMap<(usize, usize, Wire, bool), Cord>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Intro {
    /// The first bake pours in from the top.
    Pour,
    /// Entering a level is the camera's move, so devices are already there.
    Still,
    Live,
}

pub fn port(r: Rect, at: f32) -> f32 {
    let inset = 12.0 * r.width() / WIDTH;
    r.left() + inset + at * (r.width() - inset * 2.0)
}

fn spread(i: usize, n: usize) -> f32 {
    if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 }
}

/// Above this many, files from outside the level are shown by folder.
const MAX_OUTSIDE: usize = 14;

struct Device {
    size: Vec2,
    place: Place,
}

#[derive(Default)]
struct Joint {
    broken: bool,
    count: usize,
    /// The first file-to-file edge, for its port.
    names: Vec<String>,
    /// The files at the receiving end.
    users: BTreeSet<String>,
}

impl Scene {
    #[cfg(test)]
    pub fn get(&self, path: &str) -> Option<&Node> {
        self.index.get(path).map(|&i| &self.nodes[i])
    }

    /// The device a file is, or is inside of.
    pub fn device_of(&self, file: &str) -> Option<usize> {
        self.stands.get(file).copied().filter(|&i| self.nodes[i].alive())
    }

    pub fn bounds(&self) -> Option<Rect> {
        let devices = self.nodes.iter().filter(|n| n.alive()).map(|n| n.home).reduce(|a, b| a.union(b))?;
        let ways = self.cords.values().filter(|c| c.dying.is_none()).map(|c| c.way.1);
        Some(ways.fold(devices, |r, w| r.union(Rect::from_two_pos(pos2(w.x, w.y1), pos2(w.x, w.y2)))))
    }

    /// Takes on a new graph, plan or level. Everything that differs starts moving.
    pub fn sync(&mut self, graph: &Graph, tree: &Tree, plan: &BTreeMap<String, Planned>, level: &str, hand: Option<&Spots>, (now, intro): (f64, Intro)) {
        self.version += 1;
        // Every wire in the project, planned ones included, between files.
        let mut wires: Vec<(&str, &str, Wire, bool, Option<&EdgeInfo>)> =
            graph.edges.iter().map(|((a, b, k), e)| (a.as_str(), b.as_str(), *k, false, Some(e))).collect();
        let known = |p: &str| graph.nodes.contains_key(p) || plan.contains_key(p);
        for (p, n) in plan {
            let uses = n.uses.iter().map(|u| (u, Wire::Import));
            for (from, kind) in uses.chain(n.listens.iter().map(|l| (&l.0, Wire::Event))) {
                let real = graph.edges.contains_key(&(from.clone(), p.clone(), kind));
                if !real && from != p && known(from) {
                    wires.push((from, p, kind, true, None));
                }
            }
        }
        // Outside files that touch this level, and how often each is used by it, less how often it uses it.
        let mut outside: BTreeMap<&str, i64> = BTreeMap::new();
        for &(a, b, ..) in &wires {
            match (within(level, a), within(level, b)) {
                (false, true) => *outside.entry(a).or_default() += 1,
                (true, false) => *outside.entry(b).or_default() -= 1,
                _ => {}
            }
        }
        // Few are shown as themselves, many by folder, and if that is still many, by top folder.
        let group = |files: BTreeSet<&str>| -> BTreeMap<String, String> {
            let folder = |f: &str, dir: &str| if dir.is_empty() { f.to_string() } else { format!("{dir}/") };
            let by_parent: BTreeMap<&str, String> = files.iter().map(|f| (*f, folder(f, parent(f)))).collect();
            // Standing for a folder we are in would be the level standing next to itself.
            let by_parent: BTreeMap<&str, String> =
                by_parent.into_iter().map(|(f, id)| (f, if within(parent(f), level) { f.to_string() } else { id })).collect();
            let many = by_parent.values().collect::<BTreeSet<_>>().len() > MAX_OUTSIDE;
            let device = |f: &&str| {
                let id = match () {
                    _ if files.len() <= MAX_OUTSIDE => f.to_string(),
                    _ if many => {
                        // The widest folder that doesn't hold this level too.
                        let shared = ancestors(level).find(|a| within(a, f)).unwrap_or("");
                        tree.device(shared, f).unwrap_or_else(|| f.to_string())
                    }
                    _ => by_parent[f].clone(),
                };
                (f.to_string(), id)
            };
            files.iter().map(device).collect()
        };
        // One thing is one device, on the side it has the most to do with: above what it gives to, below what it uses.
        let elsewhere = group(outside.keys().copied().collect());
        let mut lean: BTreeMap<&str, i64> = BTreeMap::new();
        for (f, id) in &elsewhere {
            *lean.entry(id).or_default() += outside[f.as_str()];
        }
        let inside: BTreeMap<String, String> =
            tree.under(level).filter_map(|f| Some((f.clone(), tree.device(level, f)?))).collect();

        self.stands.clear();
        let mut devices: BTreeMap<String, Device> = BTreeMap::new();
        for id in inside.values() {
            devices.entry(id.clone()).or_insert(Device { size: Vec2::ZERO, place: Place::Inside });
        }
        for (&id, &n) in &lean {
            let place = if n >= 0 { Place::Above } else { Place::Below };
            devices.entry(id.to_string()).or_insert(Device { size: Vec2::ZERO, place });
        }
        // From elsewhere, only the files that have to do with this level.
        let mut members: HashMap<&str, Vec<&String>> = HashMap::new();
        for (f, id) in inside.iter().chain(&elsewhere) {
            members.entry(id).or_default().push(f);
        }
        // A full level gets shorter devices, or its names would be too small to read when it all fits.
        let tall = if inside.values().collect::<BTreeSet<_>>().len() > 12 { 14 } else { 34 };
        for (id, d) in &mut devices {
            let body = match id.strip_suffix('/') {
                Some(_) => (members[id.as_str()].len().div_ceil(TILES) as f32).clamp(3.0, 9.0) * TILE.y,
                // A file from elsewhere is a reference: its name, and where it lives.
                None if d.place != Place::Inside => 0.0,
                None => match graph.nodes.get(id) {
                    Some(n) => n.facts.lines.len().clamp(5, tall) as f32 * LINE,
                    None => 52.0,
                },
            };
            // Whole steps of the grid, so that what stands under it can be on the grid too.
            d.size = vec2(WIDTH, ((HEAD + BODY_PAD * 2.0 + body) / GRID).ceil() * GRID);
        }

        let mut joints: BTreeMap<(String, String, Wire, bool), Joint> = BTreeMap::new();
        for (a, b, kind, planned, e) in wires {
            // Wires between two outside files aren't this level's business.
            let (from, to) = match (inside.get(a), inside.get(b)) {
                (Some(from), Some(to)) => (from, to),
                (Some(from), None) => (from, &elsewhere[b]),
                (None, Some(to)) => (&elsewhere[a], to),
                (None, None) => continue,
            };
            if from == to {
                continue;
            }
            let (from, to) = (from.clone(), to.clone());
            let j = joints.entry((from, to, kind, planned)).or_default();
            j.count += 1;
            j.users.insert(b.to_string());
            if let Some(e) = e {
                j.broken |= e.broken;
                if j.count == 1 {
                    j.names = e.names.clone();
                }
            }
        }
        // Two folders that use each other are placed by the stronger direction.
        let mut flow: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for (k, j) in joints.iter().filter(|j| j.0.2 == Wire::Import) {
            *flow.entry((&k.0, &k.1)).or_default() += j.count;
        }
        let flow: Vec<(String, String)> = flow
            .iter()
            .filter(|(k, n)| flow.get(&(k.1, k.0)).is_none_or(|back| *n >= back))
            .map(|(k, _)| (k.0.to_string(), k.1.to_string()))
            .collect();
        let placed = layout(&devices.iter().map(|(k, d)| (k.clone(), (d.size, d.place))).collect(), &flow);
        let (top, tall) = {
            let all = placed.values().copied().reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
            (all.top(), all.height().max(1.0))
        };

        let mut fresh: HashSet<usize> = HashSet::new();
        for (id, &target) in &placed {
            let i = *self.index.entry(id.clone()).or_insert_with(|| {
                self.nodes.push(Node::new(id, target));
                self.nodes.len() - 1
            });
            let n = &mut self.nodes[i];
            if n.born == f64::MAX || n.dying.is_some() {
                n.born = match intro {
                    Intro::Pour => now + 0.8 * ((target.top() - top) / tall) as f64,
                    Intro::Still => now - GROW * 2.0,
                    Intro::Live => now,
                };
                n.dying = None;
                n.rect = target;
                fresh.insert(i);
            }
            (n.target, n.home) = (target, target);
            n.place = devices[id].place;
            n.folder = None;
            n.ghost = None;
            n.facts = None;
            n.problems.clear();
            n.loose = 0;
            if id.ends_with('/') {
                let dir = id.trim_end_matches('/');
                let mut group = String::new();
                let mut shade = false;
                let mut f = Folder::default();
                for &file in &members[id.as_str()] {
                    let sub = tree.device(dir, file).filter(|d| d.ends_with('/')).unwrap_or_default();
                    if sub != group {
                        shade = !shade;
                        group = sub;
                    }
                    let Some(info) = graph.nodes.get(file) else {
                        f.tiles.push(Tile::Ghost);
                        continue;
                    };
                    f.files += 1;
                    let emits = !info.facts.emits.is_empty() || info.facts.posts;
                    f.tiles.push(match () {
                        _ if !info.problems.is_empty() => Tile::Broken,
                        _ if emits => Tile::Emitter,
                        _ => Tile::Plain(shade),
                    });
                    // Trouble shows on every level above it, so it can be followed down.
                    n.problems.extend(info.problems.iter().map(|q| Problem { line: q.line, msg: format!("{}: {}", &file[dir.len() + 1..], q.msg) }));
                }
                if f.files == 0 {
                    n.ghost = Some(format!("{} planned", if f.tiles.len() == 1 { "1 file".into() } else { format!("{} files", f.tiles.len()) }));
                }
                n.folder = Some(f);
            } else if let Some(info) = graph.nodes.get(id) {
                n.facts = Some(info.facts.clone());
                n.problems = info.problems.clone();
                n.loose = info.loose.len();
            } else {
                n.ghost = Some(plan.get(id).map(|p| p.note.clone()).unwrap_or_default());
            }
        }
        for (f, id) in inside.iter().chain(&elsewhere) {
            self.stands.insert(f.clone(), self.index[id]);
        }
        for n in &mut self.nodes {
            if !placed.contains_key(&n.id) && n.alive() {
                n.dying = Some(now);
            }
        }

        // Outlets: one per export, then one per event, like Max's one per output.
        let mut in_wires: HashMap<usize, Vec<(usize, Wire, bool)>> = HashMap::new();
        let mut keep: HashMap<(usize, usize, Wire, bool), (Joint, usize)> = HashMap::new();
        for n in &mut self.nodes {
            let (exports, emits) = n.facts.as_ref().map_or((0, 0), |f| (f.exports.len(), f.emits.len() + usize::from(f.posts)));
            let emits = emits.min(MAX_PORTS / 2);
            n.outlets = vec![false; exports.min(MAX_PORTS - emits)];
            n.outlets.extend(vec![true; emits]);
        }
        for ((from, to, kind, planned), j) in joints {
            let (a, b) = (self.index[&from], self.index[&to]);
            in_wires.entry(b).or_default().push((a, kind, planned));
            let n = &mut self.nodes[a];
            let event = kind == Wire::Event;
            if !n.outlets.contains(&event) {
                // Folders, side-effect imports, stores and plans still need somewhere to leave from.
                n.outlets.push(event);
            }
            let slot = n.facts.as_ref().and_then(|f| {
                if event {
                    let k = f.emits.iter().position(|e| j.names.contains(e))?;
                    Some(n.outlets.iter().position(|e| *e)? + k)
                } else {
                    f.exports.iter().position(|e| j.names.contains(e))
                }
            });
            let first = n.outlets.iter().position(|e| *e == event).unwrap_or(0);
            let slot = slot.filter(|&s| n.outlets.get(s) == Some(&event)).unwrap_or(first);
            keep.insert((a, b, kind, planned), (j, slot));
        }
        for (i, n) in self.nodes.iter_mut().enumerate() {
            let wires = in_wires.get(&i).map_or(&[][..], |w| w);
            // A folder takes everything in one place, and so does it give.
            let kinds: BTreeSet<bool> = wires.iter().map(|w| w.1 == Wire::Event).collect();
            n.inlets = if n.folder.is_some() { kinds.into_iter().collect() } else { vec![false; wires.len().min(MAX_PORTS)] };
        }
        // Inlets take their cords in the order the providers stand, so cords cross less.
        let mut in_at: HashMap<(usize, usize, Wire, bool), f32> = HashMap::new();
        for (b, mut w) in in_wires {
            w.sort_by(|x, y| self.nodes[x.0].target.center().x.total_cmp(&self.nodes[y.0].target.center().x).then(x.cmp(y)));
            let (count, ports) = (w.len(), self.nodes[b].inlets.len());
            for (k, (a, kind, planned)) in w.into_iter().enumerate() {
                let event = kind == Wire::Event;
                let folder = self.nodes[b].folder.is_some();
                let p = if folder { self.nodes[b].inlets.iter().position(|e| *e == event).unwrap_or(0) } else { k * ports / count };
                self.nodes[b].inlets[p] |= event;
                in_at.insert((a, b, kind, planned), spread(p, ports));
            }
        }
        for (k, c) in &mut self.cords {
            if !keep.contains_key(k) && c.dying.is_none() {
                c.dying = Some(now);
            }
        }
        let mut new = vec![];
        for (k, (j, slot)) in keep {
            let (a, b) = (&self.nodes[k.0], &self.nodes[k.1]);
            let ready = a.born.max(b.born);
            let out_at = spread(slot, a.outlets.len());
            let c = self.cords.entry(k).or_insert(Cord {
                from: k.0,
                to: k.1,
                kind: k.2,
                planned: k.3,
                broken: false,
                count: 0,
                out_at,
                in_at: 0.0,
                way: Default::default(),
                merges: false,
                born: f64::MAX,
                dying: None,
                lit: 1.0,
                flow: 0.0,
                moved: 0.0,
                users: vec![],
            });
            if c.born == f64::MAX || c.dying.is_some() {
                // The device lands first, then its cords write themselves in.
                c.born = if intro == Intro::Still { now - 10.0 } else { (ready + GROW * 0.5).max(now) };
                c.dying = None;
                new.push(k);
            }
            (c.broken, c.count, c.out_at, c.in_at) = (j.broken, j.count, out_at, in_at[&k]);
            c.users = j.users.into_iter().collect();
        }

        let ids: Vec<usize> = placed.keys().map(|id| self.index[id]).collect();
        if let Some(hand) = hand {
            self.place(&ids, hand);
            self.wire(&ids, true);
        } else {
            // Straight routes, which may push rows apart to make room for themselves.
            self.wire(&ids, false);
        }
        for k in new {
            let c = self.cords.get_mut(&k).unwrap();
            c.way.0 = c.way.1;
        }
        for i in ids {
            let n = &mut self.nodes[i];
            n.target = n.home;
            if fresh.contains(&i) {
                n.rect = n.home;
            }
        }
    }

    /// Puts devices where they were put before, and the others near what they have to do with.
    fn place(&mut self, ids: &[usize], hand: &Spots) {
        let (known, others): (Vec<usize>, Vec<usize>) = ids.iter().partition(|&&i| hand.contains_key(&self.nodes[i].id));
        let mut taken: Vec<(usize, Rect)> = vec![];
        for i in known {
            let n = &mut self.nodes[i];
            n.home = Rect::from_min_size(hand[&n.id], n.home.size());
            taken.push((i, n.home));
        }
        for i in others {
            let size = self.nodes[i].home.size();
            let ends = |from: bool| -> Vec<Rect> {
                let other = |c: &Cord| if from { (c.to == i).then_some(c.from) } else { (c.from == i).then_some(c.to) };
                self.cords.values().filter(|c| c.dying.is_none()).filter_map(other).filter_map(|o| taken.iter().find(|t| t.0 == o)).map(|t| t.1).collect()
            };
            let (above, below) = (ends(true), ends(false));
            let x = |r: &[Rect]| r.iter().map(|r| r.left()).sum::<f32>() / r.len() as f32;
            let all = taken.iter().map(|t| t.1).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
            let want = match () {
                _ if !above.is_empty() => pos2(x(&above), above.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max) + GRID * 3.0),
                _ if !below.is_empty() => pos2(x(&below), below.iter().map(|r| r.top()).fold(f32::MAX, f32::min) - GRID * 3.0 - size.y),
                _ => pos2(all.left(), all.bottom() + GRID * 3.0),
            };
            let rects: Vec<Rect> = taken.iter().map(|t| t.1).collect();
            let home = Rect::from_min_size(free_spot(want, size, &rects), size);
            self.nodes[i].home = home;
            taken.push((i, home));
        }
    }

    /// Devices were moved by hand: their cords go along at once.
    pub fn rewire(&mut self) {
        self.version += 1;
        let ids: Vec<usize> = (0..self.nodes.len()).filter(|&i| self.nodes[i].alive()).collect();
        self.wire(&ids, true);
        self.cords.values_mut().for_each(|c| c.way.0 = c.way.1);
    }

    /// Finds a way for every cord. Where devices stand in rows those can move apart for it, where `free` they don't.
    fn wire(&mut self, ids: &[usize], free: bool) {
        let slot: HashMap<usize, usize> = ids.iter().enumerate().map(|(k, &i)| (i, k)).collect();
        let homes: Vec<Rect> = ids.iter().map(|&i| self.nodes[i].home).collect();
        let mut cords: Vec<&mut Cord> = self.cords.values_mut().filter(|c| c.dying.is_none()).collect();
        let nets: Vec<Net> = cords
            .iter()
            .map(|c| {
                let (from, to, event) = (slot[&c.from], slot[&c.to], c.kind == Wire::Event);
                Net {
                    from,
                    to,
                    out_x: port(homes[from], c.out_at),
                    in_x: port(homes[to], c.in_at),
                    out: (from, c.out_at.to_bits(), event),
                    inlet: (to, c.in_at.to_bits(), event),
                }
            })
            .collect();
        let (ways, shift) = if free { (around(&homes, &nets), vec![0.0; homes.len()]) } else { route(&homes, &nets) };
        for ((c, w), merges) in cords.iter_mut().zip(ways).zip(merging(&nets)) {
            (c.way.1, c.merges) = (w, merges);
        }
        for (&i, dy) in ids.iter().zip(shift) {
            let n = &mut self.nodes[i];
            n.home = n.home.translate(vec2(0.0, dy));
        }
    }

    /// Moves everything one step. Returns whether anything is still moving.
    pub fn step(&mut self, dt: f32, now: f64) -> bool {
        let k = 1.0 - (-dt * 8.0).exp();
        let (mut busy, mut turning) = (false, false);
        let mut ease = |r: &mut Rect, t: Rect| {
            let off = (r.min - t.min).length() + (r.max - t.max).length();
            if off < 0.2 {
                *r = t;
            } else {
                *r = Rect::from_min_max(r.min + (t.min - r.min) * k, r.max + (t.max - r.max) * k);
                busy = true;
            }
        };
        for n in &mut self.nodes {
            let t = n.target;
            ease(&mut n.rect, t);
        }
        for c in self.cords.values_mut() {
            let (w, t) = (&mut c.way.0, c.way.1);
            let off = (w.y1 - t.y1).abs() + (w.x - t.x).abs() + (w.y2 - t.y2).abs();
            if off < 0.2 {
                *w = t;
            } else {
                *w = Way { y1: w.y1 + (t.y1 - w.y1) * k, x: w.x + (t.x - w.x) * k, y2: w.y2 + (t.y2 - w.y2) * k };
                turning = true;
            }
        }
        self.cords.retain(|_, c| c.dying.is_none_or(|d| now < d + SHRINK));
        busy |= turning || self.nodes.iter().any(|n| now < n.born + GROW || now < n.touched + 1.2 || n.dying.is_some_and(|d| now < d + SHRINK));
        busy | self.cords.values().any(|c| now < c.born + WRITE || c.dying.is_some())
    }

    /// It runs back up, against the way the level reads: the two ends use each other.
    pub fn back(&self, c: &Cord) -> bool {
        self.nodes[c.to].home.top() < self.nodes[c.from].home.bottom()
    }

    pub fn ends(&self, c: &Cord, now: f64) -> (Pos2, Pos2) {
        let (a, b) = (self.nodes[c.from].drawn(now), self.nodes[c.to].drawn(now));
        (pos2(port(a, c.out_at), a.bottom()), pos2(port(b, c.in_at), b.top()))
    }
}
