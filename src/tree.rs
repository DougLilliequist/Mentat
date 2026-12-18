//! Folders as levels. Each level shows its own files and, as one device
//! each, the folders in it; the rest of the project stays out of sight.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Dir {
    files: usize,
    dirs: BTreeSet<String>,
}

/// Folders are paths without a trailing slash, and the root is "".
#[derive(Default)]
pub struct Tree {
    files: BTreeSet<String>,
    dirs: BTreeMap<String, Dir>,
}

fn parent(p: &str) -> &str {
    crate::resolve::parent(p)
}

pub fn within(dir: &str, path: &str) -> bool {
    dir.is_empty() || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

impl Tree {
    pub fn new<'a>(paths: impl Iterator<Item = &'a String>) -> Self {
        let mut t = Tree::default();
        t.dirs.insert(String::new(), Dir::default());
        for p in paths {
            let mut dir = parent(p);
            t.dirs.entry(dir.into()).or_default().files += 1;
            while !dir.is_empty() {
                let up = parent(dir);
                if !t.dirs.entry(up.into()).or_default().dirs.insert(dir.into()) {
                    break;
                }
                dir = up;
            }
            t.files.insert(p.clone());
        }
        t
    }

    pub fn is_dir(&self, p: &str) -> bool {
        self.dirs.contains_key(p)
    }

    /// The level that shows `dir`: a folder that only holds one folder is skipped, and one that is
    /// gone gives way to the nearest that isn't.
    pub fn settle(&self, dir: &str) -> String {
        let mut at = dir;
        while !self.dirs.contains_key(at) && !at.is_empty() {
            at = parent(at);
        }
        while let Some(d) = self.dirs.get(at)
            && d.files == 0
            && d.dirs.len() == 1
        {
            at = d.dirs.first().unwrap();
        }
        at.into()
    }

    /// The level above, or `None` at the top.
    pub fn up(&self, level: &str) -> Option<String> {
        let mut at = level;
        while !at.is_empty() {
            at = parent(at);
            if self.settle(at) == at {
                return Some(at.into());
            }
        }
        None
    }

    /// From the top level down to `level`, which is last.
    pub fn trail(&self, level: &str) -> Vec<String> {
        let mut t = vec![level.to_string()];
        while let Some(up) = self.up(t.last().unwrap()) {
            t.push(up);
        }
        t.reverse();
        t
    }

    /// Every file below a folder.
    pub fn under<'a>(&'a self, dir: &'a str) -> impl Iterator<Item = &'a String> {
        let from = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        self.files.range(from..).take_while(move |f| within(dir, f))
    }

    /// The device that stands for `file` on `level`: the file itself, or `folder/`. `None` when it is elsewhere.
    pub fn device(&self, level: &str, file: &str) -> Option<String> {
        if !within(level, file) {
            return None;
        }
        let skip = if level.is_empty() { 0 } else { level.len() + 1 };
        Some(match file[skip..].find('/') {
            None => file.into(),
            Some(i) => format!("{}/", self.settle(&file[..skip + i])),
        })
    }

    /// The deepest level that has all of `files` in it.
    pub fn common(&self, files: &[String]) -> String {
        self.settle(common_dir(files))
    }
}

/// The deepest folder that has all of `files` in it, "" for none.
pub fn common_dir(files: &[String]) -> &str {
    let Some(first) = files.first() else { return "" };
    let mut at = parent(first);
    while !files.iter().all(|f| within(at, f)) {
        at = parent(at);
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        let files: Vec<String> =
            ["a/b/x.js", "a/b/c/y.js", "a/b/d/e/z.js", "a/b-side/w.js", "main.js"].iter().map(|s| s.to_string()).collect();
        let t = Tree::new(files.iter());
        assert_eq!(t.settle(""), "");
        assert_eq!(t.settle("a/b/d"), "a/b/d/e", "nothing to see in a folder that holds one folder");
        assert_eq!(t.settle("a/b/gone/deep"), "a/b");
        assert_eq!(t.device("", "a/b/x.js").unwrap(), "a/");
        assert_eq!(t.device("a/b", "a/b/d/e/z.js").unwrap(), "a/b/d/e/");
        assert_eq!(t.device("a/b", "a/b-side/w.js"), None);
        assert_eq!(t.trail("a/b/d/e"), ["", "a", "a/b", "a/b/d/e"]);
        assert_eq!(t.under("a/b").count(), 3);
        assert_eq!(t.common(&[files[0].clone(), files[1].clone()]), "a/b");
        // One source folder and nothing else: that folder is the top.
        let one = Tree::new(["src/a.js".to_string()].iter());
        assert_eq!((one.settle(""), one.up("src")), ("src".into(), None));
    }
}
