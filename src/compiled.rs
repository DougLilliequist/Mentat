//! Cords for the compiled languages, which need the whole project in view: C and C++ includes, Go packages, and the
//! types C# and Java name. None of these turns a file red unless the build would fail on it too: an include path, a
//! library or a namespace can come from outside what Mentat reads.

use crate::lang::{ImportKind, Lang, Problem};
use crate::resolve::{Config, Files, Graph, Wire, ancestors, file_name, join, parent};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub type Bad = Vec<(String, Problem, Option<String>)>;

pub fn wire(g: &mut Graph, files: &Files, cfg: &Config, root: &Path, bad: &mut Bad) {
    includes(g, files, cfg);
    go(g, files, cfg, root, bad);
    // Only the typed languages the project has: each keeps its own names.
    let mut langs: Vec<Lang> = vec![];
    for f in files.values().filter(|f| f.lang.by_types()) {
        if !langs.contains(&f.lang) {
            langs.push(f.lang);
        }
    }
    for lang in langs {
        types(g, files, lang);
    }
}

/// Every `#include`, `.include`, `require` and `res://` path: the readers mark them `Include` or `SystemInclude`.
fn includes(g: &mut Graph, files: &Files, cfg: &Config) {
    let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
    for p in files.keys() {
        by_name.entry(file_name(p)).or_default().push(p);
    }
    for (p, f) in files {
        for i in &f.imports {
            let local = match i.kind {
                ImportKind::Include => true,
                ImportKind::SystemInclude => false,
                _ => continue,
            };
            // Godot's `res://` is the folder that has `project.godot`.
            if let Some(rest) = i.spec.strip_prefix("res://") {
                let base = ancestors(parent(p)).find(|a| cfg.godot_roots.contains(*a)).unwrap_or("");
                if let Some(to) = join(base, rest).filter(|t| files.contains_key(t)) {
                    g.wire(&to, p, Wire::Import, &[]);
                }
                continue;
            }
            if let Some(to) = include(files, &by_name, p, &i.spec, local) {
                g.wire(&to, p, Wire::Import, &[]);
            }
        }
    }
}

/// Next to the includer, then in the folders above it and their `include`, `src` and `lib`; last, the file of that name whose
/// path ends in the include, nearest the includer. A system include (`<x.h>`) skips the first, and the last unless it
/// names a folder: `<string.h>` is the system's, `<leveldb/db.h>` may be the project's.
fn include(files: &Files, by_name: &HashMap<&str, Vec<&str>>, from: &str, spec: &str, local: bool) -> Option<String> {
    let spec = spec.trim_start_matches("./");
    // No file of that name in the project (`<stdio.h>`, `<vector>`): nothing to look for.
    let named = by_name.get(file_name(spec))?;
    let dir = parent(from);
    let mut tries: Vec<String> = vec![];
    if local {
        tries.extend(join(dir, spec));
    }
    for a in ancestors(dir) {
        for base in ["", "include/", "src/", "lib/"] {
            tries.extend(join(a, &format!("{base}{spec}")));
        }
    }
    if let Some(hit) = tries.into_iter().find(|t| files.contains_key(t)) {
        return Some(hit);
    }
    if !local && !spec.contains('/') {
        return None;
    }
    let ends = |p: &str| p == spec || p.strip_suffix(spec).is_some_and(|head| head.ends_with('/'));
    let shared = |p: &str| p.bytes().zip(from.bytes()).take_while(|(a, b)| a == b).count();
    named.iter().filter(|p| ends(p)).max_by_key(|p| shared(p)).map(|p| p.to_string())
}

/// A Go package is a folder. Its files see each other's names with no import; another package's names come as
/// `pkg.Name`, from the files that declare them.
fn go(g: &mut Graph, files: &Files, cfg: &Config, root: &Path, bad: &mut Bad) {
    let mut folders: HashMap<&str, Vec<&str>> = HashMap::new();
    for p in files.iter().filter(|f| f.1.lang == Lang::Go).map(|f| f.0.as_str()) {
        folders.entry(parent(p)).or_default().push(p);
    }
    let module_of = |p: &str| ancestors(parent(p)).find_map(|a| cfg.go_mods.get(a));
    for (p, f) in files.iter().filter(|f| f.1.lang == Lang::Go) {
        // The names of `t` this file uses: bare, or as `<prefix>Name`.
        let pick = |t: &str, prefix: &str| -> Vec<String> {
            let used = |e: &String| if prefix.is_empty() { f.uses.contains(e) } else { f.uses.contains(&format!("{prefix}{e}")) };
            files[t].exports.iter().filter(|e| used(e)).cloned().collect()
        };
        for &s in &folders[parent(p)] {
            if s != p.as_str() && files[s].space == f.space {
                let names = pick(s, "");
                if !names.is_empty() {
                    g.wire(s, p, Wire::Import, &names);
                }
            }
        }
        for i in f.imports.iter().filter(|i| i.kind == ImportKind::Package) {
            let under = |m: &str| i.spec == m || crate::tree::within(m, &i.spec);
            let Some((dir, module)) = cfg.go_mods.iter().filter(|(_, m)| under(m)).max_by_key(|(_, m)| m.len()) else { continue };
            let Some(folder) = join(dir, &i.spec[module.len()..]) else { continue };
            let pkg: Vec<&str> = folders.get(folder.as_str()).into_iter().flatten().copied().filter(|t| !t.ends_with("_test.go")).collect();
            if pkg.is_empty() {
                // In this file's own module, and not there at all: `go build` stops here too.
                if module_of(p) == Some(module) && !root.join(&folder).exists() {
                    let problem = Problem { line: i.line, msg: format!("can't find package `{}`", i.spec) };
                    bad.push((p.clone(), problem, Some(i.spec.clone())));
                }
                continue;
            }
            let local = i.names.first().cloned().unwrap_or_else(|| files[pkg[0]].space.clone());
            for t in pkg {
                let names = match local.as_str() {
                    "_" => continue,
                    "." => pick(t, ""),
                    l => pick(t, &format!("{l}.")),
                };
                if !names.is_empty() {
                    g.wire(t, p, Wire::Import, &names);
                }
            }
        }
    }
}

/// The typed languages: a type comes from the file that declares it, when its namespace (or package) is in view of the
/// file that names it: its own and, in C#, those around it; the ones it imports; and C#'s global usings. Swift's files
/// of one module, and Ruby's constants, are all in one space (`""`).
fn types(g: &mut Graph, files: &Files, lang: Lang) {
    let nested = lang == Lang::CSharp;
    let mut declared: HashMap<&str, HashMap<&str, Vec<&str>>> = HashMap::new();
    let mut global: Vec<&str> = vec![];
    for (p, f) in files.iter().filter(|f| f.1.lang == lang) {
        for e in &f.exports {
            declared.entry(f.space.as_str()).or_default().entry(e.as_str()).or_default().push(p);
        }
        global.extend(f.imports.iter().filter(|i| i.names.iter().any(|n| n == "global")).map(|i| i.spec.as_str()));
    }
    for (p, f) in files.iter().filter(|f| f.1.lang == lang) {
        let mut seen: Vec<&str> = if nested { around(&f.space) } else { vec![f.space.as_str()] };
        let mut one: Vec<(&str, &str)> = vec![];
        for s in f.imports.iter().filter(|i| i.kind == ImportKind::Using).map(|i| i.spec.as_str()).chain(global.iter().copied()) {
            match s.strip_suffix(".*") {
                Some(pkg) => seen.push(pkg),
                None => {
                    // A namespace (C#), or one type in one (`a.b.C`, a static using, a Java import).
                    seen.push(s);
                    one.extend(s.rsplit_once('.'));
                }
            }
        }
        seen.sort_unstable();
        seen.dedup();
        let mut from: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        let mut add = |space: &str, name: &str| {
            // Declared in more than a few files, it is a namespace reopened (Ruby's `module Sinatra`), not a type.
            let list = declared.get(space).and_then(|d| d.get(name)).filter(|l| l.len() <= 3);
            for &t in list.into_iter().flatten() {
                if t != p.as_str() {
                    from.entry(t).or_default().push(name.to_string());
                }
            }
        };
        // Each space once; only those that declare something.
        for s in seen.iter().filter(|s| declared.contains_key(*s)) {
            for u in &f.uses {
                add(s, u);
            }
        }
        for (space, name) in one {
            add(space, name);
        }
        for (t, mut names) in from {
            names.sort_unstable();
            names.dedup();
            g.wire(t, p, Wire::Import, &names);
        }
    }
}

/// `A.B.C` sees `A.B.C`, `A.B`, `A` and the global namespace.
fn around(space: &str) -> Vec<&str> {
    let mut out = vec![space];
    let mut s = space;
    while let Some((up, _)) = s.rsplit_once('.') {
        out.push(up);
        s = up;
    }
    out.push("");
    out
}
