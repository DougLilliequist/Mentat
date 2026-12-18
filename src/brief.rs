//! What a change to a file was about, from its text before and after: the functions it touched and the lines it
//! added and took away. No guessing: only what the two texts say.

use crate::lang::Facts;
use std::collections::BTreeSet;

/// Lines of the middle part above which the two are not compared line by line: all of it counts as changed.
const COMPARED: usize = 3000;
/// And the most cells of the table that compares them: it runs between two frames, for up to a dozen files.
const CELLS: usize = 250_000;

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
    if a.len().max(b.len()) > COMPARED || a.len() * b.len() > CELLS {
        return ((head..head + b.len()).collect(), (head..head + a.len()).collect());
    }
    // The longest run in common, as a table from the ends.
    let w = b.len() + 1;
    let mut t = vec![0u16; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            t[i * w + j] = if a[i] == b[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
        }
    }
    let (mut added, mut removed) = (vec![], vec![]);
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if j < b.len() && (i == a.len() || t[i * w + j + 1] >= t[(i + 1) * w + j]) {
            added.push(head + j);
            j += 1;
        } else {
            removed.push(head + i);
            i += 1;
        }
    }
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
