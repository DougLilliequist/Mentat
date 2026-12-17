//! Places one level of the patch: the folder's own devices, with what they
//! use from elsewhere above them and what uses them below.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::collections::{BTreeMap, HashMap};

/// Everything stands on this.
pub const GRID: f32 = 20.0;
const GAP: Vec2 = vec2(40.0, 40.0);
const STAIR: f32 = 140.0;
/// Sets what is from elsewhere apart.
const MOAT: f32 = 100.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Inside,
    Above,
    Below,
}

struct Item {
    id: String,
    size: Vec2,
}

pub fn snap(p: Pos2) -> Pos2 {
    (p.to_vec2() / GRID).round().to_pos2() * GRID
}

pub fn layout(devices: &BTreeMap<String, (Vec2, Place)>, edges: &[(String, String)]) -> BTreeMap<String, Rect> {
    let inside: Vec<Item> =
        devices.iter().filter(|d| d.1.1 == Place::Inside).map(|(p, d)| Item { id: p.clone(), size: d.0 }).collect();
    let (at, size) = shelves(&inside, edges);
    let frame = Rect::from_min_size(Pos2::ZERO, size);
    let mut nodes: BTreeMap<String, Rect> =
        inside.iter().map(|t| (t.id.clone(), Rect::from_min_size(at[&t.id], t.size))).collect();

    for place in [Place::Above, Place::Below] {
        // Each stands near the devices it is wired to.
        let mut row: Vec<(f32, Item)> = devices
            .iter()
            .filter(|d| d.1.1 == place)
            .map(|(p, d)| {
                let near: Vec<f32> = edges
                    .iter()
                    .filter_map(|(a, b)| if a == p { nodes.get(b) } else { (b == p).then(|| nodes.get(a))? })
                    .map(|r| r.center().x)
                    .collect();
                let x = near.iter().sum::<f32>() / near.len().max(1) as f32;
                (x, Item { id: p.clone(), size: d.0 })
            })
            .collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
        let width = frame.width().max(1330.0);
        let mut rows: Vec<Vec<Item>> = vec![];
        let per_row = ((width + GAP.x) / (crate::scene::WIDTH + GAP.x)).floor().max(1.0) as usize;
        // Even rows: 8 over 7 places is 4 and 4, not 7 and 1.
        let each = row.len().div_ceil(row.len().div_ceil(per_row).max(1));
        for (_, t) in row {
            match rows.last_mut() {
                Some(r) if r.len() < each => r.push(t),
                _ => rows.push(vec![t]),
            }
        }
        let height = |r: &[Item]| r.iter().map(|t| t.size.y).fold(0.0, f32::max);
        let total: f32 = rows.iter().map(|r| height(r) + GAP.y).sum::<f32>() - GAP.y;
        let mut y = if place == Place::Above { frame.top() - MOAT - total } else { frame.bottom() + MOAT };
        for r in rows {
            let wide = r.iter().map(|t| t.size.x + GAP.x).sum::<f32>() - GAP.x;
            let mut x = frame.center().x - wide * 0.5;
            let h = height(&r);
            for t in r {
                // Level with the edge that faces the level's own.
                let top = if place == Place::Above { y + h - t.size.y } else { y };
                nodes.insert(t.id, Rect::from_min_size(snap(pos2(x, top)), t.size));
                x += t.size.x + GAP.x;
            }
            y += h + GAP.y;
        }
    }
    nodes
}

/// The smallest move, in steps of the grid, that gives `group` some room around it.
pub fn free_shift(group: &[Rect], taken: &[Rect]) -> Vec2 {
    let fits = |by: Vec2| group.iter().all(|g| taken.iter().all(|t| !t.intersects(g.translate(by).expand(GRID - 1.0))));
    let ring = |n: i32| (-n..=n).flat_map(move |a| [(a, -n), (a, n), (-n, a), (n, a)]).map(|(x, y)| vec2(x as f32, y as f32) * GRID);
    // A ring's corners are further off than the sides of the next few.
    let mut best: Option<Vec2> = None;
    for n in 0..400 {
        if best.is_some_and(|b| b.length() <= n as f32 * GRID) {
            break;
        }
        for by in ring(n).filter(|by| fits(*by)) {
            if best.is_none_or(|b| by.length() < b.length()) {
                best = Some(by);
            }
        }
    }
    best.unwrap_or_default()
}

/// The spot on the grid nearest to `want` where `size` has some room around it.
pub fn free_spot(want: Pos2, size: Vec2, taken: &[Rect]) -> Pos2 {
    let r = Rect::from_min_size(snap(want), size);
    r.min + free_shift(&[r], taken)
}

/// Rows of items by dependency rank, wrapped to a window-like shape.
fn shelves(items: &[Item], edges: &[(String, String)]) -> (HashMap<String, Pos2>, Vec2) {
    if items.is_empty() {
        return (HashMap::new(), Vec2::ZERO);
    }
    let index: HashMap<&str, usize> = items.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut uses = vec![vec![]; items.len()];
    for (a, b) in edges {
        if let (Some(&a), Some(&b)) = (index.get(a.as_str()), index.get(b.as_str()))
            && !uses[b].contains(&a)
        {
            uses[b].push(a);
        }
    }
    let rank = ranks(&uses);
    // Unconnected files go last, out of the way of the flow.
    let mut used = vec![false; items.len()];
    uses.iter().flatten().for_each(|&a| used[a] = true);
    let deepest = rank.iter().max().copied().unwrap_or(0);
    let rank: Vec<usize> =
        (0..items.len()).map(|i| if uses[i].is_empty() && !used[i] { deepest + 1 } else { rank[i] }).collect();

    let mut order: Vec<usize> = (0..items.len()).collect();
    let mut slot = vec![0.0f32; items.len()];
    order.sort_by_key(|&i| (rank[i], i));
    let mut start = 0;
    while start < order.len() {
        let r = rank[order[start]];
        let end = start + order[start..].iter().take_while(|&&i| rank[i] == r).count();
        // Sit under the average of what you use.
        let mean = |i: usize| match uses[i].len() {
            0 => 0.5,
            n => uses[i].iter().map(|&a| slot[a]).sum::<f32>() / n as f32,
        };
        let mut row: Vec<(f32, usize)> = order[start..end].iter().map(|&i| (mean(i), i)).collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let n = row.len().max(2) as f32 - 1.0;
        for (k, &(_, i)) in row.iter().enumerate() {
            order[start + k] = i;
            slot[i] = k as f32 / n;
        }
        start = end;
    }

    let area: f32 = items.iter().map(|t| (t.size.x + GAP.x) * (t.size.y + GAP.y)).sum();
    let widest = items.iter().map(|t| t.size.x).fold(0.0, f32::max);
    let width = (area * 1.9).sqrt().max(widest);
    let mut at = HashMap::new();
    let (mut x, mut y, mut h, mut w) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut last = rank[order[0]];
    let mut row: Vec<usize> = vec![];
    for i in order {
        let t = &items[i];
        let full = x > 0.0 && x + t.size.x > width;
        // Ranks may share a row only while no wire runs between them.
        let below = rank[i] != last && row.iter().any(|a| uses[i].contains(a));
        if full || below {
            (x, y, h) = (0.0, y + h + GAP.y, 0.0);
            row.clear();
        }
        last = rank[i];
        row.push(i);
        at.insert(t.id.clone(), pos2(x, y));
        x += t.size.x + GAP.x;
        h = h.max(t.size.y);
        w = w.max(x - GAP.x);
    }
    let mut rows: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, t) in items.iter().enumerate() {
        rows.entry(at[&t.id].y.to_bits()).or_default().push(i);
    }
    if rows.len() == items.len() && (3..=6).contains(&rows.len()) {
        // A lone column would hide every cord that skips a device, so it becomes a staircase.
        w = widest + STAIR * (rows.len() - 1) as f32;
        for (k, i) in rows.values().flatten().enumerate() {
            at.get_mut(&items[*i].id).unwrap().x = k as f32 * STAIR;
        }
    } else {
        let mut side = -0.5;
        for row in rows.values() {
            let wide = row.iter().map(|&i| items[i].size.x + GAP.x).sum::<f32>() - GAP.x;
            let mut dx = (w - wide) * 0.5;
            if row.len() == 1 && w >= widest + STAIR {
                // Same reason: single devices in a wider level step from side to side.
                dx += STAIR * side;
                side = -side;
            }
            dx = (dx / GRID).round() * GRID;
            row.iter().for_each(|&i| at.get_mut(&items[i].id).unwrap().x += dx);
        }
    }
    (at, vec2(w, y + h))
}

/// Longest path from a provider, with each import cycle sharing one rank (Tarjan, iterative).
fn ranks(uses: &[Vec<usize>]) -> Vec<usize> {
    let n = uses.len();
    let (mut index, mut low, mut comp) = (vec![usize::MAX; n], vec![0; n], vec![usize::MAX; n]);
    let (mut stack, mut next, mut comps) = (vec![], 0, 0);
    let mut rank_of: Vec<usize> = vec![];
    for s in 0..n {
        if index[s] != usize::MAX {
            continue;
        }
        let mut work = vec![(s, 0)];
        while let Some(&mut (v, ref mut k)) = work.last_mut() {
            if *k == 0 {
                index[v] = next;
                low[v] = next;
                next += 1;
                stack.push(v);
            }
            if let Some(&u) = uses[v].get(*k) {
                *k += 1;
                if index[u] == usize::MAX {
                    work.push((u, 0));
                } else if comp[u] == usize::MAX {
                    low[v] = low[v].min(index[u]);
                }
                continue;
            }
            work.pop();
            if let Some(&(p, _)) = work.last() {
                low[p] = low[p].min(low[v]);
            }
            if low[v] == index[v] {
                let at = stack.iter().rposition(|&u| u == v).unwrap();
                let members = stack.split_off(at);
                members.iter().for_each(|&m| comp[m] = comps);
                // Providers finish first, so their ranks are known.
                let r = members.iter().flat_map(|&m| &uses[m]).filter(|&&u| comp[u] != comps).map(|&u| rank_of[comp[u]] + 1).max();
                rank_of.push(r.unwrap_or(0));
                comps += 1;
            }
        }
    }
    comp.into_iter().map(|c| rank_of[c]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_survive_cycles() {
        // 0 ← 1 ⇄ 2 ← 3
        assert_eq!(ranks(&[vec![], vec![0, 2], vec![1], vec![2]]), [0, 1, 1, 2]);
    }

    #[test]
    fn nothing_overlaps_and_providers_sit_above() {
        let place = |i: usize| [Place::Inside, Place::Inside, Place::Above, Place::Below][i % 4];
        let devices: BTreeMap<String, (Vec2, Place)> =
            (0..60).map(|i| (format!("f{i}.js"), (vec2(200.0, 50.0 + (i * 37 % 120) as f32), place(i)))).collect();
        let edges = vec![("f1.js".to_string(), "f5.js".to_string()), ("f2.js".to_string(), "f1.js".to_string())];
        let l = layout(&devices, &edges);
        let r: Vec<Rect> = l.values().copied().collect();
        for i in 0..r.len() {
            for j in 0..i {
                assert!(!r[i].shrink(1.0).intersects(r[j].shrink(1.0)));
            }
        }
        assert!(l["f1.js"].top() < l["f5.js"].top());
        let of = |p: Place| l.iter().filter(|d| devices[d.0].1 == p).map(|d| *d.1).reduce(|a, b| a.union(b)).unwrap();
        assert!(of(Place::Above).bottom() < of(Place::Inside).top());
        assert!(of(Place::Inside).bottom() < of(Place::Below).top());
    }
}
