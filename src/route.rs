//! Straight cords: every turn is a right angle, no cord runs behind a device
//! it doesn't belong to, and cords that share an end share a line.
//!
//! Rows of devices have channels between them. A cord leaves its device into
//! the channel below, runs along a lane there, and if its other end is further
//! away, takes a clear column to the channel above that. Lanes are packed per
//! channel, and channels grow to hold them.

use eframe::egui::Rect;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const LANE: f32 = 7.0;
const COLUMN: f32 = 5.0;
/// Between a lane or column and the nearest device.
const CLEAR: f32 = 8.0;
const MAX_CHANNEL: f32 = 260.0;

pub struct Net {
    pub from: usize,
    pub to: usize,
    /// Where the ports are, and what tells one from the next.
    pub out_x: f32,
    pub in_x: f32,
    pub out: (usize, u32, bool),
    pub inlet: (usize, u32, bool),
}

impl Net {
    fn ends(&self) -> (Key, Key) {
        (Key::Out(self.out.0, self.out.1, self.out.2), Key::In(self.inlet.0, self.inlet.1, self.inlet.2))
    }
}

/// Down to `y1`, along to `x`, down to `y2`, along to the inlet.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Way {
    pub y1: f32,
    pub x: f32,
    pub y2: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Key {
    Out(usize, u32, bool),
    In(usize, u32, bool),
}

#[derive(Default)]
struct Run {
    left: f32,
    right: f32,
    tops: Vec<f32>,
    bottoms: Vec<f32>,
}

/// Which nets share their line with others at the inlet's end, rather than at the outlet's.
pub fn merging(nets: &[Net]) -> Vec<bool> {
    let mut busy: HashMap<Key, usize> = HashMap::new();
    for n in nets {
        let (a, b) = n.ends();
        *busy.entry(a).or_default() += 1;
        *busy.entry(b).or_default() += 1;
    }
    nets.iter().map(|n| busy[&n.ends().0] < busy[&n.ends().1]).collect()
}

/// Returns a way for each net, and how far down each device has to move to make room.
pub fn route(devices: &[Rect], nets: &[Net]) -> (Vec<Way>, Vec<f32>) {
    // Rows are whatever overlaps vertically.
    let mut order: Vec<usize> = (0..devices.len()).collect();
    order.sort_by(|&a, &b| devices[a].top().total_cmp(&devices[b].top()));
    let mut bands: Vec<(f32, f32)> = vec![];
    let mut row = vec![0; devices.len()];
    for i in order {
        let r = devices[i];
        match bands.last_mut() {
            Some(b) if r.top() < b.1 => b.1 = b.1.max(r.bottom()),
            _ => bands.push((r.top(), r.bottom())),
        }
        row[i] = bands.len() - 1;
    }
    if bands.is_empty() {
        return (vec![], vec![]);
    }

    // A net belongs to its busier end, so a hub's cords read as one tree.
    let mut busy: HashMap<Key, usize> = HashMap::new();
    for n in nets {
        let (a, b) = n.ends();
        *busy.entry(a).or_default() += 1;
        *busy.entry(b).or_default() += 1;
    }
    let key: Vec<Key> = nets
        .iter()
        .zip(merging(nets))
        .map(|(n, merges)| if merges { n.ends().1 } else { n.ends().0 })
        .collect();

    // Columns. Channel `r` is the one above row `r`.
    let channels: Vec<(usize, usize)> = nets.iter().map(|n| (row[n.from] + 1, row[n.to])).collect();
    let mut walls: HashMap<(usize, usize), Vec<(f32, f32)>> = HashMap::new();
    let mut columns: Vec<(Key, f32, usize, usize)> = vec![];
    let mut xs = vec![0.0; nets.len()];
    let mut turn: Vec<usize> = (0..nets.len()).collect();
    turn.sort_by_key(|&i| (std::cmp::Reverse(busy[&key[i]]), key[i], i));
    for i in turn {
        let (n, (c1, c2)) = (&nets[i], channels[i]);
        if c1 == c2 {
            xs[i] = n.in_x;
            continue;
        }
        // Rows between the two channels, whichever way the cord goes.
        let (lo, hi) = (c1.min(c2), c1.max(c2));
        let walls = walls.entry((lo, hi)).or_insert_with(|| {
            let mut w: Vec<(f32, f32)> = (0..devices.len())
                .filter(|&d| (lo..hi).contains(&row[d]))
                .map(|d| (devices[d].left() - CLEAR, devices[d].right() + CLEAR))
                .collect();
            w.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f32, f32)> = vec![];
            for (l, r) in w {
                match merged.last_mut() {
                    Some(m) if l <= m.1 => m.1 = m.1.max(r),
                    _ => merged.push((l, r)),
                }
            }
            merged
        });
        let cost = |x: f32| {
            let bends = 12.0 * ((x - n.out_x).abs() > 0.5) as u8 as f32 + 12.0 * ((x - n.in_x).abs() > 0.5) as u8 as f32;
            let mut own = false;
            let mut crowd = 0;
            for c in columns.iter().filter(|c| c.2 <= hi && c.3 >= lo) {
                if c.0 == key[i] {
                    own |= (c.1 - x).abs() < 0.5;
                } else if (c.1 - x).abs() < COLUMN - 0.5 {
                    crowd += 1;
                }
            }
            (x - n.out_x).abs() + (x - n.in_x).abs() + bends + if own { 0.0 } else { 40.0 } + crowd as f32 * 400.0
        };
        let mut best = (f32::MAX, n.in_x);
        let mut offer = |x: f32| {
            let c = cost(x);
            if c < best.0 {
                best = (c, x);
            }
        };
        let mut left = f32::MIN;
        for (l, r) in walls.iter().copied().chain([(f32::MAX, f32::MAX)]) {
            if left <= l {
                let fit = |x: f32| x.max(left).min(l);
                for x in [fit(n.out_x), fit(n.in_x)] {
                    for step in -12..=12 {
                        offer(fit(x + step as f32 * COLUMN));
                    }
                }
                columns.iter().filter(|c| c.0 == key[i] && c.1 >= left && c.1 <= l).for_each(|c| offer(c.1));
            }
            left = r;
        }
        xs[i] = best.1;
        columns.push((key[i], best.1, lo, hi));
    }

    // Lanes: what each key occupies in each channel.
    let mut runs: Vec<BTreeMap<Key, Run>> = (0..=bands.len()).map(|_| BTreeMap::new()).collect();
    for (i, n) in nets.iter().enumerate() {
        let (c1, c2) = channels[i];
        let mut add = |c: usize, a: f32, b: f32, tops: &[f32], bottoms: &[f32]| {
            let r = runs[c].entry(key[i]).or_insert(Run { left: f32::MAX, right: f32::MIN, ..Default::default() });
            (r.left, r.right) = (r.left.min(a.min(b)), r.right.max(a.max(b)));
            r.tops.extend(tops);
            r.bottoms.extend(bottoms);
        };
        if c1 == c2 {
            add(c1, n.out_x, n.in_x, &[n.out_x], &[n.in_x]);
        } else if c1 < c2 {
            add(c1, n.out_x, xs[i], &[n.out_x], &[xs[i]]);
            add(c2, xs[i], n.in_x, &[xs[i]], &[n.in_x]);
        } else {
            add(c1, n.out_x, xs[i], &[n.out_x, xs[i]], &[]);
            add(c2, xs[i], n.in_x, &[], &[xs[i], n.in_x]);
        }
    }
    let lanes: Vec<(HashMap<Key, usize>, usize)> = runs.iter().map(pack).collect();

    // Channels grow to fit, and everything under them moves down.
    let mut shift = vec![0.0; bands.len()];
    let mut start = vec![0.0; bands.len() + 1];
    let mut pitch = vec![LANE; bands.len() + 1];
    let mut down = 0.0;
    for c in 0..=bands.len() {
        let count = lanes[c].1.max(1) as f32;
        let tall = (count - 1.0) * LANE;
        if c == 0 {
            start[c] = bands[0].0 - CLEAR * 2.0 - tall;
        } else if c == bands.len() {
            start[c] = bands[c - 1].1 + down + CLEAR * 2.0;
        } else {
            let gap = bands[c].0 - bands[c - 1].1;
            let room = gap.max((tall + CLEAR * 4.0).min(MAX_CHANNEL));
            let used = tall.min(room - CLEAR * 4.0);
            pitch[c] = if count > 1.0 { used / (count - 1.0) } else { 0.0 };
            // Whole steps of the grid, so the devices stay on it.
            let step = crate::layout::GRID;
            let room = gap + ((room - gap) / step).ceil() * step;
            start[c] = bands[c - 1].1 + down + (room - used) * 0.5;
            down += room - gap;
            shift[c] = down;
        }
    }
    let y = |c: usize, k: &Key| start[c] + lanes[c].0[k] as f32 * pitch[c];
    let ways = (0..nets.len()).map(|i| Way { y1: y(channels[i].0, &key[i]), x: xs[i], y2: y(channels[i].1, &key[i]) }).collect();
    (ways, row.iter().map(|&r| shift[r]).collect())
}

/// Ways between devices that stand wherever someone put them, so there are no rows to run between.
/// Each net takes the cheapest of the ways that follow the edges of devices.
pub fn around(devices: &[Rect], nets: &[Net]) -> Vec<Way> {
    let walls: Vec<Rect> = devices.iter().map(|d| d.expand(CLEAR - 1.0)).collect();
    let mut busy: HashMap<Key, usize> = HashMap::new();
    for n in nets {
        let (a, b) = n.ends();
        *busy.entry(a).or_default() += 1;
        *busy.entry(b).or_default() += 1;
    }
    let key: Vec<Key> = nets.iter().zip(merging(nets)).map(|(n, m)| if m { n.ends().1 } else { n.ends().0 }).collect();
    let mut turn: Vec<usize> = (0..nets.len()).collect();
    turn.sort_by_key(|&i| (std::cmp::Reverse(busy[&key[i]]), key[i], i));

    let edges: Vec<f32> = devices.iter().flat_map(|d| (0..4).flat_map(|k| [d.top() - CLEAR - k as f32 * LANE, d.bottom() + CLEAR + k as f32 * LANE])).collect();
    let sides: Vec<f32> = devices.iter().flat_map(|d| (0..3).flat_map(|k| [d.left() - CLEAR - k as f32 * COLUMN, d.right() + CLEAR + k as f32 * COLUMN])).collect();
    // How far one can go sideways at `y` from `x`.
    let extent = |y: f32, x: f32| {
        walls.iter().filter(|w| w.top() < y && y < w.bottom()).fold((f32::MIN, f32::MAX), |(l, r), w| {
            if w.right() <= x { (l.max(w.right()), r) } else if w.left() >= x { (l, r.min(w.left())) } else { (x, x) }
        })
    };
    // Lines that are taken: along x or not, where, from, to, and whose.
    let mut lines: Vec<(bool, f32, f32, f32, Key)> = vec![];
    let mut ways = vec![Way::default(); nets.len()];
    for i in turn {
        let n = &nets[i];
        let (top, end) = (devices[n.from].bottom(), devices[n.to].top());
        let down = walls.iter().filter(|w| w.left() < n.out_x && n.out_x < w.right() && w.top() > top).map(|w| w.top()).fold(f32::MAX, f32::min);
        let up = walls.iter().filter(|w| w.left() < n.in_x && n.in_x < w.right() && w.bottom() < end).map(|w| w.bottom()).fold(f32::MIN, f32::max);
        let (own, taken) = (key[i], &lines);
        let mine = |across: bool| taken.iter().filter(move |l| l.0 == across && l.4 == own).map(|l| l.1);
        // The heights worth turning at, nearest to the straight line first.
        let heights = |from: f32, to: f32, x: f32| {
            let half = (top + end) * 0.5;
            let mut v: Vec<f32> = edges.iter().copied().chain(mine(true)).chain([half, from, to]).filter(|y| y.is_finite() && from <= *y && *y <= to).collect();
            v.sort_by(f32::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() < 1.0);
            let off = |y: f32| (y - top).abs() + (y - end).abs() + (y - half).abs() * 0.1;
            v.sort_by(|a, b| off(*a).total_cmp(&off(*b)));
            v.truncate(40);
            v.into_iter().map(|y| (y, extent(y, x))).collect::<Vec<_>>()
        };
        let (y1s, y2s) = (heights(top + CLEAR, down, n.out_x), heights(up, end - CLEAR, n.in_x));
        let mut found: Vec<(f32, Way)> = vec![];
        for &(y1, (l1, r1)) in &y1s {
            for &(y2, (l2, r2)) in &y2s {
                let (l, r) = (l1.max(l2), r1.min(r2));
                let (lo, hi) = (y1.min(y2), y1.max(y2));
                let mut best = (f32::MAX, n.in_x);
                for x in [n.out_x, n.in_x].into_iter().chain(mine(false)).chain(sides.iter().copied()).filter(|x| l <= *x && *x <= r) {
                    let bends = [(y1, n.out_x), (y2, n.in_x)].iter().filter(|b| (x - b.1).abs() > 0.5).count() as f32;
                    let cost = (x - n.out_x).abs() + (x - n.in_x).abs() + (y1 - top) + (hi - lo) + (end - y2) + bends * 30.0 + ((y1 - y2).abs() * 0.01).min(1.0);
                    if cost < best.0 && !walls.iter().any(|w| w.left() < x && x < w.right() && w.top() < hi && w.bottom() > lo) {
                        best = (cost, x);
                    }
                }
                if best.0 < f32::MAX {
                    found.push((best.0, Way { y1, x: best.1, y2 }));
                }
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let parts = |w: &Way| {
            [(false, n.out_x, top, w.y1), (true, w.y1, n.out_x, w.x), (false, w.x, w.y1, w.y2), (true, w.y2, w.x, n.in_x), (false, n.in_x, w.y2, end)]
                .map(|(across, at, a, b)| (across, at, a.min(b), a.max(b), key[i]))
        };
        // Of the good ones, the one that leaves other cords alone.
        let crowded = |w: &Way| {
            let on = |p: &(bool, f32, f32, f32, Key)| lines.iter().any(|l| l.0 == p.0 && l.4 != p.4 && (l.1 - p.1).abs() < 3.0 && l.3.min(p.3) - l.2.max(p.2) > 2.0);
            parts(w).iter().filter(|p| p.3 - p.2 > 2.0 && on(p)).count() as f32 * 90.0
        };
        let way = found.iter().take(48).map(|(c, w)| (c + crowded(w), *w)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|b| b.1);
        ways[i] = way.unwrap_or(Way { y1: top + CLEAR, x: n.in_x, y2: end - CLEAR });
        lines.extend(parts(&ways[i]));
    }
    ways
}

/// Puts each run on a lane, topmost first.
fn pack(runs: &BTreeMap<Key, Run>) -> (HashMap<Key, usize>, usize) {
    let mut keys: Vec<(&Key, &Run)> = runs.iter().filter(|r| r.1.right - r.1.left > 0.5).collect();
    // Nested brackets instead of crossings: of those going right, the rightmost turns first.
    let mean = |v: &[f32], or: f32| if v.is_empty() { or } else { v.iter().sum::<f32>() / v.len() as f32 };
    let rank = |r: &Run| {
        let (t, b) = (mean(&r.tops, r.left), mean(&r.bottoms, r.right));
        if b > t { -t } else { t }
    };
    keys.sort_by(|a, b| rank(a.1).total_cmp(&rank(b.1)).then(a.0.cmp(b.0)));
    let n = keys.len();
    // One that comes down where another goes down has to turn off before it, or they'd share that line.
    let above = |a: &Run, b: &Run| a.tops.iter().any(|t| b.bottoms.iter().any(|x| (t - x).abs() < 3.0));
    let before: Vec<BTreeSet<usize>> = (0..n).map(|b| (0..n).filter(|&a| a != b && above(keys[a].1, keys[b].1)).collect()).collect();
    let mut lane: Vec<Option<usize>> = vec![None; n];
    let mut taken: Vec<Vec<(f32, f32)>> = vec![];
    for _ in 0..n {
        let waits = |i: usize| before[i].iter().filter(|&&a| lane[a].is_none()).count();
        let i = (0..n).filter(|&i| lane[i].is_none()).min_by_key(|&i| waits(i)).unwrap();
        let first = before[i].iter().filter_map(|&a| lane[a]).map(|l| l + 1).max().unwrap_or(0);
        let r = keys[i].1;
        let free = |l: usize| taken.get(l).is_none_or(|t: &Vec<(f32, f32)>| t.iter().all(|o| r.right + LANE < o.0 || o.1 + LANE < r.left));
        let l = (first..).find(|&l| free(l)).unwrap();
        if taken.len() <= l {
            taken.resize(l + 1, vec![]);
        }
        taken[l].push((r.left, r.right));
        lane[i] = Some(l);
    }
    // Straight drops need no lane of their own.
    let mut out: HashMap<Key, usize> = runs.keys().map(|k| (*k, 0)).collect();
    out.extend(keys.iter().zip(lane).map(|(k, l)| (*k.0, l.unwrap())));
    (out, taken.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    /// Wherever the devices are put, cords find a way past them.
    #[test]
    fn cords_go_around_devices_in_any_place() {
        let mut dice = 7u32;
        let mut roll = |n: u32| {
            dice = dice.wrapping_mul(1103515245).wrapping_add(12345);
            (dice >> 16) % n
        };
        let (mut through, mut all) = (0, 0);
        for _ in 0..40 {
            let mut devices: Vec<Rect> = vec![];
            for _ in 0..16 {
                let size = vec2(200.0, 60.0 + roll(6) as f32 * 20.0);
                let at = crate::layout::free_spot(pos2(roll(60) as f32 * 20.0, roll(45) as f32 * 20.0), size, &devices);
                devices.push(Rect::from_min_size(at, size));
            }
            let nets: Vec<Net> = (0..24)
                .map(|k| {
                    let a = roll(16) as usize;
                    let b = (a + 1 + roll(15) as usize) % 16;
                    Net { from: a, to: b, out_x: devices[a].left() + 12.0, in_x: devices[b].left() + 12.0 + (k % 14) as f32 * 13.0, out: (a, 0, false), inlet: (b, k, false) }
                })
                .collect();
            for (n, w) in nets.iter().zip(around(&devices, &nets)) {
                let p = [
                    pos2(n.out_x, devices[n.from].bottom()),
                    pos2(n.out_x, w.y1),
                    pos2(w.x, w.y1),
                    pos2(w.x, w.y2),
                    pos2(n.in_x, w.y2),
                    pos2(n.in_x, devices[n.to].top()),
                ];
                all += 1;
                through += p.windows(2).any(|s| devices.iter().any(|d| d.shrink(0.5).intersects(Rect::from_two_pos(s[0], s[1])))) as usize;
            }
        }
        // Five pieces can't get out of every corner. Those run behind a device.
        assert!(through * 30 < all, "{through} of {all}");
    }

    #[test]
    fn cords_go_around_devices_and_dont_share_lines() {
        // Three rows of four, with cords up, down, sideways and past rows.
        let mut devices: Vec<Rect> =
            (0..12).map(|i| Rect::from_min_size(pos2((i % 4) as f32 * 240.0, (i / 4) as f32 * 150.0), vec2(200.0, 100.0))).collect();
        let pairs = [(0, 4), (0, 5), (0, 9), (1, 8), (1, 11), (2, 10), (5, 6), (9, 2), (3, 7), (7, 8), (4, 11), (6, 9)];
        let net = |&(a, b): &(usize, usize)| Net {
            from: a,
            to: b,
            out_x: devices[a].left() + 12.0,
            in_x: devices[b].left() + 12.0 + (a * 13) as f32,
            out: (a, 0, false),
            inlet: (b, a as u32, false),
        };
        let nets: Vec<Net> = pairs.iter().map(net).collect();
        let (ways, shift) = route(&devices, &nets);
        for (d, s) in devices.iter_mut().zip(&shift) {
            *d = d.translate(vec2(0.0, *s));
        }
        let mut lines: Vec<(usize, Rect)> = vec![];
        for (n, w) in nets.iter().zip(&ways) {
            let p = [
                pos2(n.out_x, devices[n.from].bottom()),
                pos2(n.out_x, w.y1),
                pos2(w.x, w.y1),
                pos2(w.x, w.y2),
                pos2(n.in_x, w.y2),
                pos2(n.in_x, devices[n.to].top()),
            ];
            for s in p.windows(2) {
                let r = Rect::from_two_pos(s[0], s[1]);
                assert!(devices.iter().all(|d| !d.shrink(0.5).intersects(r)), "{} to {} runs through a device", n.from, n.to);
                for (from, other) in &lines {
                    let both = r.expand(0.4).intersect(other.expand(0.4));
                    let shared = both.is_positive() && both.width().max(both.height()) > 2.0;
                    assert!(*from == n.from || !shared, "{} and {from} share a line", n.from);
                }
                lines.push((n.from, r));
            }
        }
    }
}
