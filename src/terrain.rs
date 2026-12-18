//! The whole project as one wide map, as in an RTS: folders are regions, inside each other as higher
//! ground, and files are buildings, as big as they are long. Rows of what a folder holds, tallest first.

use crate::resolve::Graph;
use eframe::egui::{Pos2, Rect, Vec2, vec2};
use std::collections::{BTreeMap, HashMap};

pub struct Region {
    /// "" for the project itself.
    pub path: String,
    pub rect: Rect,
    /// 0 for the project, 1 for its folders, and so on.
    pub depth: usize,
    /// It has folders in it, not only files.
    pub holds: bool,
}

pub struct Building {
    pub path: String,
    pub rect: Rect,
    pub broken: bool,
}

pub struct Terrain {
    /// Each region comes before the ones inside it.
    pub regions: Vec<Region>,
    pub buildings: Vec<Building>,
    pub bounds: Rect,
    /// Where each region and building is, by path.
    at: HashMap<String, Rect>,
}

const GAP: f32 = 10.0;
const PAD: f32 = 12.0;
/// Room above what a region holds, for its name.
pub const TOP: f32 = 28.0;

/// A building's side for a file of `lines`.
pub fn side(lines: usize) -> f32 {
    (18.0 + (lines as f32).sqrt() * 2.4).round()
}

#[derive(Default)]
struct Folder {
    dirs: BTreeMap<String, Folder>,
    files: Vec<(String, usize)>,
}

enum Item {
    File(String, f32),
    Dir(String, Block),
}

impl Item {
    fn size(&self) -> Vec2 {
        match self {
            Item::File(_, s) => Vec2::splat(*s),
            Item::Dir(_, b) => b.size,
        }
    }
}

struct Block {
    size: Vec2,
    items: Vec<(Vec2, Item)>,
}

pub fn lay(g: &Graph) -> Terrain {
    let mut root = Folder::default();
    for (p, n) in &g.nodes {
        let mut at = &mut root;
        let mut dir = String::new();
        let parts: Vec<&str> = p.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            dir = if dir.is_empty() { part.to_string() } else { format!("{dir}/{part}") };
            at = at.dirs.entry(dir.clone()).or_default();
        }
        at.files.push((p.clone(), n.facts.lines.len()));
    }
    // Wide, as a map is.
    let block = pack(&root, 2.4);
    let mut t = Terrain { bounds: Rect::from_min_size(Pos2::ZERO, block.size), regions: vec![], buildings: vec![], at: HashMap::new() };
    t.regions.push(Region { path: String::new(), rect: t.bounds, depth: 0, holds: !root.dirs.is_empty() });
    place(&block, Pos2::ZERO, 1, g, &mut t);
    let regions = t.regions.iter().map(|r| (r.path.clone(), r.rect));
    t.at = regions.chain(t.buildings.iter().map(|b| (b.path.clone(), b.rect))).collect();
    t
}

fn pack(f: &Folder, aspect: f32) -> Block {
    let mut items: Vec<Item> = f.dirs.iter().map(|(p, d)| Item::Dir(p.clone(), pack(d, 1.5))).collect();
    items.extend(f.files.iter().map(|(p, l)| Item::File(p.clone(), side(*l))));
    // Tallest first, so a row is about as tall as what is in it; names stay in order within a height.
    items.sort_by(|a, b| b.size().y.total_cmp(&a.size().y));
    let widest = items.iter().map(|i| i.size().x).fold(0.0, f32::max);
    let all: f32 = items.iter().map(|i| i.size().x + GAP).sum();
    // Rows of several widths; the one that wastes least, and is nearest the shape asked for.
    let cost = |s: Vec2| s.x * s.y * (1.0 + (s.x / s.y / aspect).ln().abs());
    let best = (0..=16)
        .map(|k| widest + (all - widest).max(0.0) * (k as f32 / 16.0).powi(2))
        .map(|w| shelves(&items, w))
        .min_by(|a, b| cost(a.0).total_cmp(&cost(b.0)))
        .unwrap_or((Vec2::ZERO, vec![]));
    let placed = items.into_iter().zip(best.1).map(|(i, at)| (at, i)).collect();
    Block { size: best.0 + vec2(PAD * 2.0, TOP + PAD), items: placed }
}

/// Rows no wider than `width`: their size, and where each item goes.
fn shelves(items: &[Item], width: f32) -> (Vec2, Vec<Vec2>) {
    let (mut x, mut y, mut row, mut right) = (0.0, 0.0, 0.0f32, 0.0f32);
    let mut at = vec![];
    for i in items {
        let s = i.size();
        if x > 0.0 && x + s.x > width {
            (x, y, row) = (0.0, y + row + GAP, 0.0);
        }
        at.push(vec2(PAD + x, TOP + y));
        x += s.x + GAP;
        row = row.max(s.y);
        right = right.max(x - GAP);
    }
    (vec2(right, y + row), at)
}

fn place(b: &Block, at: Pos2, depth: usize, g: &Graph, t: &mut Terrain) {
    for (o, i) in &b.items {
        let min = at + *o;
        match i {
            Item::File(p, s) => t.buildings.push(Building { path: p.clone(), rect: Rect::from_min_size(min, Vec2::splat(*s)), broken: !g.nodes[p].problems.is_empty() }),
            Item::Dir(p, inner) => {
                let holds = inner.items.iter().any(|(_, i)| matches!(i, Item::Dir(..)));
                t.regions.push(Region { path: p.clone(), rect: Rect::from_min_size(min, inner.size), depth, holds });
                place(inner, min, depth + 1, g, t);
            }
        }
    }
}

impl Terrain {
    pub fn building_at(&self, w: Pos2) -> Option<usize> {
        self.buildings.iter().position(|b| b.rect.contains(w))
    }

    /// The deepest region there.
    pub fn region_at(&self, w: Pos2) -> Option<usize> {
        self.regions.iter().rposition(|r| r.rect.contains(w))
    }

    pub fn rect_of(&self, path: &str) -> Option<Rect> {
        self.at.get(path).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, analyze};
    use crate::resolve::NodeInfo;
    use crate::tree::within;
    use std::sync::Arc;

    #[test]
    fn regions_hold_their_buildings() {
        let mut g = Graph::default();
        for (p, lines) in [("main.js", 3), ("src/a.js", 400), ("src/b.js", 10), ("src/deep/c.js", 50), ("src/deep/d.js", 1), ("docs/e.js", 5)] {
            let facts = Arc::new(analyze(Lang::Js, &"x;\n".repeat(lines)));
            g.nodes.insert(p.into(), NodeInfo { facts, problems: vec![], loose: vec![] });
        }
        let t = lay(&g);
        let mut regions: Vec<_> = t.regions.iter().map(|r| (r.path.as_str(), r.depth)).collect();
        assert_eq!(regions[0], ("", 0), "the project first");
        regions.sort();
        assert_eq!(regions, [("", 0), ("docs", 1), ("src", 1), ("src/deep", 2)]);
        assert_eq!(t.buildings.len(), 6);
        assert!(t.bounds.width() > t.bounds.height(), "wide: {:?}", t.bounds);
        for b in &t.buildings {
            for r in t.regions.iter().filter(|r| within(&r.path, &b.path)) {
                assert!(r.rect.contains_rect(b.rect), "{} in {}", b.path, r.path);
            }
            for c in t.buildings.iter().filter(|c| c.path != b.path) {
                assert!(!b.rect.intersects(c.rect), "{} and {}", b.path, c.path);
            }
        }
        let big = t.rect_of("src/a.js").unwrap();
        assert!(big.width() > t.rect_of("src/b.js").unwrap().width(), "a long file is a big building");
        assert_eq!(t.region_at(t.rect_of("src/deep/c.js").unwrap().center()).map(|i| t.regions[i].path.as_str()), Some("src/deep"));
    }
}
