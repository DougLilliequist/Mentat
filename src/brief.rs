//! What a change to a file was about, from its text before and after: the functions it touched and the lines it
//! added and took away. No guessing: only what the two texts say.

use crate::lang::Facts;
use std::collections::BTreeSet;

/// The most lines added and taken away that are found one by one; a bigger change counts as changed all through. The cost
/// grows with the change, not with the file: it runs between two frames, for up to a dozen files.
const EDITS: usize = 1000;
/// And the most lines compared, which a long file reaches with fewer edits.
const WORK: usize = 4_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Brief {
    /// "changed sort(), render() · +12 −3".
    pub text: String,
    /// Lines of the new text that are new or different, counted from 0.
    pub lines: BTreeSet<usize>,
}

/// The lines of `new` that are not in `old`, and the lines of `old` that are not in `new`, counted from 0.
fn diff(old: &[&str], new: &[&str]) -> (Vec<usize>, Vec<usize>) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let (added, removed) = myers(a, b).unwrap_or_else(|| ((0..b.len()).collect(), (0..a.len()).collect()));
    (added.into_iter().map(|j| head + j).collect(), removed.into_iter().map(|i| head + i).collect())
}

/// Myers' shortest edit: for each count of edits `d`, how far along `a` each diagonal `k = x - y` gets. `None` past `EDITS`.
fn myers(a: &[&str], b: &[&str]) -> Option<(Vec<usize>, Vec<usize>)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    // Per `d`, the furthest x on each diagonal from -d to d, at `k + d`.
    let mut trace: Vec<Vec<u32>> = vec![];
    let at = |v: &Vec<u32>, d: isize, k: isize| v[(k + d) as usize] as isize;
    let most = EDITS.min(WORK / (a.len() + b.len()).max(1)) as isize;
    for d in 0..=(n + m).min(most) {
        let mut v = vec![0u32; 2 * d as usize + 1];
        for k in (-d..=d).step_by(2) {
            let mut x = match trace.last() {
                None => 0,
                Some(p) if k == -d || (k != d && at(p, d - 1, k - 1) < at(p, d - 1, k + 1)) => at(p, d - 1, k + 1),
                Some(p) => at(p, d - 1, k - 1) + 1,
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                (x, y) = (x + 1, y + 1);
            }
            v[(k + d) as usize] = x as u32;
            if x >= n && y >= m {
                trace.push(v);
                return Some(back(&trace, n, m));
            }
        }
        trace.push(v);
    }
    None
}

/// From the end back to the start: each step of `d` was one line added (down) or taken away (right).
fn back(trace: &[Vec<u32>], n: isize, m: isize) -> (Vec<usize>, Vec<usize>) {
    let at = |d: usize, k: isize| trace[d][(k + d as isize) as usize] as isize;
    let (mut added, mut removed) = (vec![], vec![]);
    let (mut x, mut y) = (n, m);
    for d in (1..trace.len()).rev() {
        let (k, e) = (x - y, d as isize);
        let down = k == -e || (k != e && at(d - 1, k - 1) < at(d - 1, k + 1));
        let pk = if down { k + 1 } else { k - 1 };
        let px = at(d - 1, pk);
        let py = px - pk;
        if down {
            added.push(py as usize);
        } else {
            removed.push(px as usize);
        }
        (x, y) = (px, py);
    }
    added.reverse();
    removed.reverse();
    (added, removed)
}

/// Names, a few at most.
pub fn few(names: &[String]) -> String {
    let mut out: Vec<String> = names.iter().take(3).map(|n| format!("{n}()")).collect();
    if names.len() > 3 {
        out.push(format!("+{}", names.len() - 3));
    }
    out.join(", ")
}

/// What changed from `old` to `new`, or nothing when the text is the same.
pub fn of(old: &Facts, new: &Facts) -> Option<Brief> {
    fn text(f: &Facts) -> Vec<&str> {
        f.lines.iter().map(|l| l.text.trim_end()).collect()
    }
    let (before, after) = (text(old), text(new));
    let (added, removed) = diff(&before, &after);
    if added.is_empty() && removed.is_empty() {
        return None;
    }
    // A function is changed if a line in it is new, or a line of it went. New and gone ones go by name.
    let had: BTreeSet<&str> = old.funcs.iter().map(|f| f.id.as_str()).collect();
    let has: BTreeSet<&str> = new.funcs.iter().map(|f| f.id.as_str()).collect();
    let within = |l: usize, f: &crate::calls::Func| f.first <= l && l <= f.last;
    let fresh: Vec<String> = new.funcs.iter().filter(|f| !had.contains(f.id.as_str())).map(|f| f.name.clone()).collect();
    let gone: Vec<String> = old.funcs.iter().filter(|f| !has.contains(f.id.as_str())).map(|f| f.name.clone()).collect();
    let mut changed: Vec<String> = new
        .funcs
        .iter()
        .filter(|f| had.contains(f.id.as_str()))
        .filter(|f| added.iter().any(|&l| within(l, f)) || old.funcs.iter().any(|o| o.id == f.id && removed.iter().any(|&l| within(l, o))))
        .map(|f| f.name.clone())
        .collect();
    changed.dedup();
    let mut parts: Vec<String> = [("new", &fresh), ("changed", &changed), ("removed", &gone)]
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(what, names)| format!("{what} {}", few(names)))
        .collect();
    parts.push(format!("+{} −{}", added.len(), removed.len()));
    Some(Brief { text: parts.join(" · "), lines: added.into_iter().collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, analyze};

    fn lines(s: &str) -> Vec<&str> {
        s.lines().collect()
    }

    #[test]
    fn lines_apart() {
        assert_eq!(diff(&lines("a\nb\nc"), &lines("a\nb\nc")), (vec![], vec![]));
        assert_eq!(diff(&lines("a\nb\nc"), &lines("a\nx\nb\nc")), (vec![1], vec![]));
        assert_eq!(diff(&lines("a\nb\nc"), &lines("a\nc")), (vec![], vec![1]));
        // Two places apart: what is between them is not counted.
        assert_eq!(diff(&lines("a\nb\nc\nd\ne"), &lines("A\nb\nc\nd\nE")), (vec![0, 4], vec![0, 4]));
        assert_eq!(diff(&lines("a\nb"), &lines("x\ny\nz")), (vec![0, 1, 2], vec![0, 1]));
        // A long file, changed near both ends: only those lines, however far apart.
        let long: Vec<String> = (0..900).map(|i| format!("line {i}")).collect();
        let mut changed = long.clone();
        changed.insert(5, "import x;".into());
        changed[851] = "edited".into();
        changed.remove(880);
        let (old, new): (Vec<&str>, Vec<&str>) = (long.iter().map(String::as_str).collect(), changed.iter().map(String::as_str).collect());
        assert_eq!(diff(&old, &new), (vec![5, 851], vec![850, 879]));
        // A change past what is counted line by line: all of the middle.
        let other: Vec<String> = (0..900).map(|i| format!("other {i}")).collect();
        let other: Vec<&str> = other.iter().map(String::as_str).collect();
        assert_eq!(diff(&old, &other).0.len(), 900);
    }

    #[test]
    fn functions() {
        let old = analyze(Lang::Js, "export function sort(a) {\n  return a;\n}\n\nexport function draw() {\n  return 1;\n}\n\nfunction old() {}\n");
        let new = analyze(
            Lang::Js,
            "export function sort(a) {\n  a.sort();\n  return a;\n}\n\nexport function draw() {\n  return 1;\n}\n\nfunction render() {\n  draw();\n}\n",
        );
        let b = of(&old, &new).unwrap();
        assert_eq!(b.text, "new render() · changed sort() · removed old() · +4 −1");
        assert!(b.lines.contains(&1) && !b.lines.contains(&0));
        assert_eq!(of(&old, &old), None);
        // Without functions, the lines say it.
        let (a, b) = (analyze(Lang::Shader, "void main() {}\n"), analyze(Lang::Shader, "// hi\nvoid main() {}\n"));
        assert_eq!(of(&a, &b).unwrap().text, "+1 −0");
    }
}
