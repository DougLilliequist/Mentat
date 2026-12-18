//! Facts of every file in, one graph out: resolves imports to files, pairs
//! emitters with listeners, and reports what doesn't connect.

use crate::lang::{Facts, ImportKind, Lang, Problem};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Paths are relative to the project root, with `/` separators.
pub type Files = BTreeMap<String, Arc<Facts>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Wire {
    Import,
    Event,
    /// An HTTP request to one of the project's own routes, from the file that serves it to the one that sends it.
    Api,
}

#[derive(Clone, Debug)]
pub struct NodeInfo {
    pub facts: Arc<Facts>,
    pub problems: Vec<Problem>,
    /// Imports that point at nothing, as written.
    pub loose: Vec<String>,
}

/// Runs from the provider (or emitter) to the consumer (or listener).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgeInfo {
    /// Imported symbols, or event names.
    pub names: Vec<String>,
    pub broken: bool,
}

pub type EdgeKey = (String, String, Wire);

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub nodes: BTreeMap<String, NodeInfo>,
    pub edges: BTreeMap<EdgeKey, EdgeInfo>,
    /// What the check command found, already part of `nodes`.
    pub checks: BTreeMap<String, Vec<Problem>>,
}

impl Graph {
    /// The same graph without some languages, named as `Lang::label` does.
    pub fn without(&self, hidden: &BTreeSet<String>) -> Graph {
        let mut g = self.clone();
        g.nodes.retain(|_, n| !hidden.contains(n.facts.lang.label()));
        g.edges.retain(|k, _| g.nodes.contains_key(&k.0) && g.nodes.contains_key(&k.1));
        g.checks.retain(|p, _| g.nodes.contains_key(p));
        g
    }

    pub(crate) fn wire(&mut self, from: &str, to: &str, kind: Wire, names: &[String]) -> Option<&mut EdgeInfo> {
        if from == to {
            return None;
        }
        let e = self.edges.entry((from.into(), to.into(), kind)).or_default();
        for n in names {
            if !e.names.contains(n) {
                e.names.push(n.clone());
            }
        }
        Some(e)
    }

    /// The outside services the files call, each with the files that call it and how.
    pub fn services(&self) -> BTreeMap<&str, Vec<(&str, &Vec<String>)>> {
        let mut out: BTreeMap<&str, Vec<(&str, &Vec<String>)>> = BTreeMap::new();
        for (p, n) in &self.nodes {
            for (name, how) in &n.facts.services {
                out.entry(name).or_default().push((p, how));
            }
        }
        out
    }

    /// Edges that leave `path`, with the files that consume it.
    pub fn outgoing<'a>(&'a self, path: &'a str) -> impl Iterator<Item = (&'a EdgeKey, &'a EdgeInfo)> {
        self.edges.iter().filter(move |(k, _)| k.0 == path)
    }

    pub fn incoming<'a>(&'a self, path: &'a str) -> impl Iterator<Item = (&'a EdgeKey, &'a EdgeInfo)> {
        self.edges.iter().filter(move |(k, _)| k.1 == path)
    }
}

pub enum Change {
    Added(String),
    Removed(String),
    Edited(String),
    Broke(String),
    Mended(String),
}

impl Change {
    /// The file, if it is there after the change.
    pub fn written(&self) -> Option<&String> {
        match self {
            Change::Added(p) | Change::Edited(p) | Change::Broke(p) | Change::Mended(p) => Some(p),
            Change::Removed(_) => None,
        }
    }
}

/// What happened to the files between two graphs.
pub fn changes(old: &Graph, new: &Graph) -> Vec<Change> {
    let mut out = vec![];
    for (p, n) in &new.nodes {
        match old.nodes.get(p) {
            None => out.push(Change::Added(p.clone())),
            Some(o) if o.problems.is_empty() != n.problems.is_empty() => {
                out.push(if n.problems.is_empty() { Change::Mended(p.clone()) } else { Change::Broke(p.clone()) });
            }
            Some(o) if !Arc::ptr_eq(&o.facts, &n.facts) => out.push(Change::Edited(p.clone())),
            _ => {}
        }
    }
    out.extend(old.nodes.keys().filter(|p| !new.nodes.contains_key(*p)).map(|p| Change::Removed(p.clone())));
    out
}

pub fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |x| x.0)
}

pub fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

pub fn join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in rel.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Every directory from `dir` up to the root, which is "".
const STYLE_EXT: &[&str] = &["scss", "sass", "css", "less"];

/// The file a style sheet imports. Sass finds `a/b` as `a/_b.scss`, `a/b.sass`, `a/b/_index.scss` and the like, next to
/// the file first, then from the folders above it, which stand in for the build's load paths.
fn style_file(has: impl Fn(&str) -> bool, from: &str, spec: &str) -> Option<String> {
    let spec = spec.split(['?', '#']).next().filter(|s| !s.is_empty())?;
    let dir = parent(from);
    let bases: Vec<String> = match spec.strip_prefix('/') {
        Some(abs) => ancestors(dir).filter_map(|a| join(a, abs)).collect(),
        None if spec.starts_with('.') => join(dir, spec).into_iter().collect(),
        None => ancestors(dir).filter_map(|a| join(a, spec)).collect(),
    };
    let partial = |p: &str| match parent(p) {
        "" => format!("_{}", file_name(p)),
        d => format!("{d}/_{}", file_name(p)),
    };
    let named = file_name(spec).rsplit_once('.').is_some_and(|(_, e)| STYLE_EXT.contains(&e));
    for b in bases {
        let mut tries = vec![b.clone(), partial(&b)];
        if !named {
            for e in STYLE_EXT {
                tries.extend([format!("{b}.{e}"), partial(&format!("{b}.{e}"))]);
            }
            for e in STYLE_EXT {
                tries.extend([format!("{b}/_index.{e}"), format!("{b}/index.{e}")]);
            }
        }
        if let Some(hit) = tries.into_iter().find(|t| has(t)) {
            return Some(hit);
        }
    }
    None
}

pub fn ancestors(dir: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(dir);
    std::iter::from_fn(move || {
        let d = next?;
        next = (!d.is_empty()).then(|| parent(d));
        Some(d)
    })
}

enum Hit {
    File(String),
    /// On disk, but not something the patch draws (an image, a stylesheet, generated code).
    Other,
    Missing,
}

/// Configuration that changes how specifiers resolve, read once per scan.
#[derive(Default, Debug, PartialEq)]
pub struct Config {
    /// Per directory: (pattern, target). A pattern may end in `*`.
    aliases: BTreeMap<String, Vec<(String, String)>>,
    /// package.json name → its directory and entry candidates.
    packages: BTreeMap<String, (String, Vec<String>)>,
    /// Cargo package name → directory.
    crates: BTreeMap<String, String>,
    /// go.mod's directory → its module path.
    pub(crate) go_mods: BTreeMap<String, String>,
    /// Folders with a `project.godot`, where `res://` starts.
    pub(crate) godot_roots: BTreeSet<String>,
}

pub fn is_config(name: &str) -> bool {
    matches!(name, "tsconfig.json" | "jsconfig.json" | "package.json" | "Cargo.toml" | "go.mod" | "project.godot")
        || name.starts_with("vite.config.")
        || name.starts_with("svelte.config.")
}

impl Config {
    pub fn add(&mut self, path: &str, text: &str) {
        let (dir, name) = (parent(path), file_name(path));
        match name {
            "tsconfig.json" | "jsconfig.json" => {
                let Ok(v) = serde_json::from_str::<Value>(&strip_jsonc(text)) else { return };
                let opts = &v["compilerOptions"];
                let base = join(dir, opts["baseUrl"].as_str().unwrap_or(".")).unwrap_or_default();
                for (k, t) in opts["paths"].as_object().into_iter().flatten() {
                    for t in t.as_array().into_iter().flatten().filter_map(Value::as_str) {
                        if let Some(t) = join(&base, t) {
                            self.aliases.entry(dir.into()).or_default().push((k.clone(), t));
                        }
                    }
                }
            }
            "package.json" => {
                let Ok(v) = serde_json::from_str::<Value>(text) else { return };
                let Some(name) = v["name"].as_str() else { return };
                let mut entries = vec![];
                let dot = if v["exports"]["."].is_null() { &v["exports"] } else { &v["exports"]["."] };
                for e in [dot, &dot["svelte"], &dot["import"], &dot["default"], &v["module"], &v["main"]] {
                    entries.extend(e.as_str().map(str::to_string));
                }
                entries.extend(["src/index", "index", "src/main"].map(str::to_string));
                self.packages.insert(name.into(), (dir.into(), entries));
            }
            "project.godot" => {
                self.godot_roots.insert(dir.into());
            }
            "go.mod" => {
                // `module example.com/app // import "…"`: the path, without a comment after it.
                let module = text.lines().find_map(|l| l.trim().strip_prefix("module ")).and_then(|m| m.split("//").next()?.split_whitespace().next()).map(|m| m.trim_matches('"').to_string());
                if let Some(m) = module.filter(|m| !m.is_empty()) {
                    self.go_mods.insert(dir.into(), m);
                }
            }
            "Cargo.toml" => {
                let package = text.split("[package]").nth(1).unwrap_or("");
                let name = package
                    .lines()
                    .take_while(|l| !l.starts_with('['))
                    .find_map(|l| l.strip_prefix("name")?.trim_start().strip_prefix('='))
                    .map(|v| v.trim().trim_matches('"').replace('-', "_"));
                if let Some(name) = name {
                    self.crates.insert(name, dir.into());
                }
            }
            _ => {
                // `'@core': fileURLToPath(new URL('./src/core', ..))` or `'@core': './src/core'`, one per line.
                for line in text.lines().map(str::trim).filter(|l| !l.starts_with("//")) {
                    let Some((key, rest)) = line.split_once(':') else { continue };
                    let key = key.trim();
                    let quoted = key.starts_with(['\'', '"']) && key.ends_with(['\'', '"']);
                    if !quoted && !key.starts_with('$') {
                        continue;
                    }
                    let target = rest.split(['\'', '"', '`']).skip(1).step_by(2).find(|s| s.starts_with('.') || s.starts_with("src"));
                    if let Some(t) = target.and_then(|t| join(dir, t)) {
                        let key = key.trim_matches(['\'', '"']).trim_end_matches("/*");
                        let t = t.trim_end_matches("/*");
                        let list = self.aliases.entry(dir.into()).or_default();
                        list.push((key.into(), t.into()));
                        list.push((format!("{key}/*"), format!("{t}/*")));
                    }
                }
            }
        }
    }
}

/// tsconfig is JSON with comments and trailing commas, and its strings hold `/*`.
fn strip_jsonc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    let mut string = false;
    while let Some(c) = it.next() {
        if string {
            out.push(c);
            if c == '\\' {
                out.extend(it.next());
            }
            string = c != '"';
        } else if c == '/' && it.peek() == Some(&'/') {
            for c in it.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if c == '/' && it.peek() == Some(&'*') {
            let mut last = ' ';
            it.next();
            for c in it.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
        } else {
            if matches!(c, '}' | ']') {
                while out.ends_with(|c: char| c.is_whitespace() || c == ',') {
                    out.pop();
                }
            }
            string = c == '"';
            out.push(c);
        }
    }
    out
}

struct Resolver<'a> {
    root: &'a Path,
    files: &'a Files,
    cfg: &'a Config,
    on_disk: HashMap<String, bool>,
}

const WEB_EXT: &[&str] = &["ts", "js", "svelte", "tsx", "jsx", "mjs", "mts", "svelte.ts", "svelte.js", "d.ts", "json", "cjs"];

impl Resolver<'_> {
    fn exists(&mut self, p: &str) -> bool {
        *self.on_disk.entry(p.to_string()).or_insert_with(|| self.root.join(p).exists())
    }

    fn probe(&mut self, p: &str) -> Hit {
        let mut tries = vec![p.to_string()];
        tries.extend(WEB_EXT.iter().map(|e| format!("{p}.{e}")));
        if let Some(stem) = p.strip_suffix(".js") {
            tries.extend([format!("{stem}.ts"), format!("{stem}.tsx")]);
        }
        let index = if p.is_empty() { "index".into() } else { format!("{p}/index") };
        tries.extend(WEB_EXT.iter().map(|e| format!("{index}.{e}")));
        if let Some(hit) = tries.iter().find(|t| self.files.contains_key(*t)) {
            return Hit::File(hit.clone());
        }
        if tries.iter().any(|t| self.exists(t)) { Hit::Other } else { Hit::Missing }
    }

    /// `None` means an outside package.
    fn web(&mut self, from: &str, spec: &str) -> Option<Hit> {
        let spec = spec.split(['?', '#']).next().filter(|s| !s.is_empty()).unwrap_or(spec);
        let dir = parent(from);
        if spec.starts_with('.') {
            // SvelteKit writes these types when it runs.
            if spec.contains("/$types") {
                return Some(Hit::Other);
            }
            return Some(match join(dir, spec) {
                Some(p) => self.probe(&p),
                None => Hit::Other, // outside the root
            });
        }
        if let Some(abs) = spec.strip_prefix('/') {
            for a in ancestors(dir) {
                for base in [join(a, abs), join(a, &format!("public/{abs}"))].into_iter().flatten() {
                    match self.probe(&base) {
                        Hit::Missing => {}
                        hit => return Some(hit),
                    }
                }
            }
            return Some(Hit::Other);
        }
        let mut matched = false;
        for a in ancestors(dir) {
            for (pat, target) in self.cfg.aliases.get(a).into_iter().flatten() {
                let p = match pat.strip_suffix('*') {
                    Some(pre) => spec.strip_prefix(pre).map(|rest| target.replacen('*', rest, 1)),
                    None => (pat == spec).then(|| target.clone()),
                };
                if let Some(p) = p {
                    matched = true;
                    match self.probe(&p) {
                        Hit::Missing => {}
                        hit => return Some(hit),
                    }
                }
            }
            if let Some(rest) = spec.strip_prefix("$lib") {
                let lib = join(a, "src/lib").unwrap_or_default();
                if self.exists(&lib) {
                    return Some(self.probe(&join(&lib, rest).unwrap_or_default()));
                }
            }
        }
        if matched {
            return Some(Hit::Missing);
        }
        let (pkg, sub) = match self.cfg.packages.contains_key(spec) {
            true => (spec, ""),
            false => {
                let at = spec.match_indices('/').nth(usize::from(spec.starts_with('@'))).map(|m| m.0)?;
                (&spec[..at], &spec[at + 1..])
            }
        };
        let (pdir, entries) = self.cfg.packages.get(pkg)?;
        let subs = [sub.to_string(), format!("src/{sub}")];
        for e in if sub.is_empty() { entries.as_slice() } else { subs.as_slice() } {
            if let Hit::File(f) = self.probe(&join(pdir, e)?) {
                return Some(Hit::File(f));
            }
        }
        None
    }

    fn python(&mut self, from: &str, spec: &str, names: &[String]) -> Vec<Hit> {
        let dots = spec.chars().take_while(|c| *c == '.').count();
        let tail = spec[dots..].trim().replace('.', "/");
        let bases: Vec<String> = if dots > 0 {
            ancestors(parent(from)).nth(dots - 1).map(str::to_string).into_iter().collect()
        } else {
            ancestors(parent(from)).flat_map(|a| [Some(a.to_string()), join(a, "src")]).flatten().collect()
        };
        for b in &bases {
            let Some(m) = join(b, &tail) else { continue };
            let mut hits = vec![];
            for n in names {
                let sub = join(&m, n).unwrap_or_default();
                let f = [format!("{sub}.py"), format!("{sub}/__init__.py")].into_iter().find(|f| self.files.contains_key(f));
                hits.extend(f.map(Hit::File));
            }
            let own = if m.is_empty() { "__init__.py".into() } else { format!("{m}/__init__.py") };
            if hits.len() < names.len() || names.is_empty() {
                let f = [format!("{m}.py"), own].into_iter().find(|f| self.files.contains_key(f));
                hits.extend(f.map(Hit::File));
            }
            if !hits.is_empty() {
                return hits;
            }
            if self.exists(&m) || self.exists(&format!("{m}.py")) {
                return vec![Hit::Other];
            }
        }
        // An absolute import that isn't here is an installed package.
        if dots > 0 { vec![Hit::Missing] } else { vec![] }
    }
}

/// Rust modules by their path from a crate root, e.g. `[src/main.rs] a::b → src/a/b.rs`.
#[derive(Default)]
struct RustMods {
    /// (crate root file, module path) → file.
    files: HashMap<(String, Vec<String>), String>,
    /// file → (crate root file, module path).
    place: HashMap<String, (String, Vec<String>)>,
    /// Crate name → its library root.
    libs: HashMap<String, String>,
    missing: Vec<(String, usize, String)>,
}

impl RustMods {
    fn build(files: &Files, cfg: &Config) -> Self {
        let mut m = RustMods::default();
        let rust: BTreeSet<&String> = files.iter().filter(|f| f.1.lang == Lang::Rust).map(|f| f.0).collect();
        for (name, dir) in &cfg.crates {
            let lib = join(dir, "src/lib.rs").unwrap_or_default();
            if rust.contains(&lib) {
                m.libs.insert(name.clone(), lib);
            }
        }
        let is_root = |p: &str| {
            let dir = file_name(parent(p));
            matches!(file_name(p), "main.rs" | "lib.rs" | "build.rs") || matches!(dir, "bin" | "examples" | "tests" | "benches")
        };
        for p in rust.iter().filter(|p| is_root(p)) {
            m.walk(files, p, p, vec![]);
        }
        m
    }

    fn walk(&mut self, files: &Files, root: &str, file: &str, at: Vec<String>) {
        if self.files.insert((root.into(), at.clone()), file.into()).is_some() {
            return;
        }
        // A file shared by two crates keeps the first place it was found, unless that was as a stray root.
        let stray = self.place.get(file).is_some_and(|p| p.1.is_empty()) && !at.is_empty();
        if stray || !self.place.contains_key(file) {
            self.place.insert(file.into(), (root.into(), at.clone()));
        }
        let name = file_name(file);
        let dir = match at.is_empty() || name == "mod.rs" {
            true => parent(file).to_string(),
            false => file.trim_end_matches(".rs").to_string(),
        };
        for i in &files[file].imports {
            if !(i.kind == ImportKind::Mod || (i.kind == ImportKind::Soft && files[file].lang == Lang::Rust)) {
                continue;
            }
            let tries: Vec<String> = match i.names.first() {
                Some(p) => [join(parent(file), p), join(&dir, p)].into_iter().flatten().collect(),
                None => ["{}.rs", "{}/mod.rs"].iter().filter_map(|t| join(&dir, &t.replace("{}", &i.spec))).collect(),
            };
            match tries.iter().find(|t| files.contains_key(*t)) {
                Some(f) => {
                    let mut next = at.clone();
                    next.push(i.spec.clone());
                    self.walk(files, root, f, next);
                }
                None if i.kind == ImportKind::Mod => self.missing.push((file.into(), i.line, i.spec.clone())),
                None => {}
            }
        }
    }

    /// The file a path leads into, and what it names there.
    fn find(&self, file: &str, spec: &str) -> Option<(String, String)> {
        let (root, at) = self.place.get(file)?;
        let mut segs: Vec<String> = spec.split("::").filter(|s| !s.is_empty()).map(|s| s.trim_start_matches("r#").into()).collect();
        let (mut root, mut base) = (root.clone(), at.clone());
        match segs.first()?.as_str() {
            "crate" => {
                base.clear();
                segs.remove(0);
            }
            "self" | "super" => {
                while segs.first().is_some_and(|s| s == "super") {
                    base.pop()?;
                    segs.remove(0);
                }
                segs.retain(|s| s != "self");
            }
            first => {
                let mut child = base.clone();
                child.push(first.into());
                if !self.files.contains_key(&(root.clone(), child)) {
                    root = self.libs.get(first)?.clone();
                    base.clear();
                    segs.remove(0);
                }
            }
        }
        let mut full = base.clone();
        full.extend(segs);
        for n in (base.len()..=full.len()).rev() {
            if let Some(f) = self.files.get(&(root.clone(), full[..n].to_vec())) {
                return Some((f.clone(), full.get(n).cloned().unwrap_or_default()));
            }
        }
        None
    }
}

/// `checks` holds problems an outside command (tsc, cargo check, ..) reported.
pub fn build(root: &Path, files: &Files, cfg: &Config, checks: &BTreeMap<String, Vec<Problem>>) -> Graph {
    let mut g = Graph { checks: checks.clone(), ..Default::default() };
    for (p, f) in files {
        let mut problems = f.problems.clone();
        problems.extend(checks.get(p).into_iter().flatten().cloned());
        g.nodes.insert(p.clone(), NodeInfo { facts: f.clone(), problems, loose: vec![] });
    }
    let mut r = Resolver { root, files, cfg, on_disk: HashMap::new() };
    let mods = RustMods::build(files, cfg);
    let mut bad: crate::compiled::Bad = vec![];
    for (file, line, name) in &mods.missing {
        bad.push((file.clone(), Problem { line: *line, msg: format!("no file for `mod {name}`") }, Some(name.clone())));
    }
    // (consumer, specifier) → provider, to trace a listener's receiver.
    let mut origin: HashMap<(&str, &str), Option<String>> = HashMap::new();

    for (p, f) in files {
        for i in &f.imports {
            let miss = || Problem { line: i.line, msg: format!("can't find `{}`", i.spec) };
            match f.lang {
                // Includes, packages and usings wait for the whole project (`compiled::wire`).
                _ if matches!(i.kind, ImportKind::Include | ImportKind::SystemInclude | ImportKind::Package | ImportKind::Using) => {}
                Lang::Rust if i.kind == ImportKind::Asset => {
                    let to = join(parent(p), &i.spec).unwrap_or_default();
                    if files.contains_key(&to) {
                        g.wire(&to, p, Wire::Import, &[]);
                    }
                }
                Lang::Rust => {
                    let hit = mods.find(p, &i.spec);
                    if let Some((to, name)) = hit {
                        let names: Vec<String> = (!name.is_empty()).then_some(name).into_iter().collect();
                        g.wire(&to, p, Wire::Import, &names);
                    }
                }
                Lang::Python => {
                    for hit in r.python(p, &i.spec, &i.names) {
                        match hit {
                            Hit::File(to) => {
                                g.wire(&to, p, Wire::Import, &i.names);
                            }
                            Hit::Missing => bad.push((p.clone(), miss(), Some(i.spec.clone()))),
                            Hit::Other => {}
                        }
                    }
                }
                Lang::Shader => {
                    if let Some(Hit::File(to)) = r.web(p, &format!("./{}", i.spec.trim_start_matches("./"))) {
                        g.wire(&to, p, Wire::Import, &[]);
                    }
                }
                l if l.is_style() => {
                    if let Some(to) = style_file(|t| files.contains_key(t), p, &i.spec) {
                        g.wire(&to, p, Wire::Import, &[]);
                    }
                }
                _ if i.spec.contains('*') => {
                    let Some(pat) = i.spec.strip_prefix('/').map(str::to_string).or_else(|| join(parent(p), &i.spec)) else { continue };
                    for to in files.keys().filter(|f| glob(&pat, f)) {
                        g.wire(to, p, Wire::Import, &[]);
                    }
                }
                _ => {
                    let hit = r.web(p, &i.spec);
                    let mut target = None;
                    match hit {
                        Some(Hit::File(to)) => {
                            let t = &files[&to];
                            let lost: Vec<&String> =
                                i.names.iter().filter(|n| !t.open_exports && t.lang.is_web() && !t.exports.contains(n)).collect();
                            if let Some(e) = g.wire(&to, p, Wire::Import, &i.names) {
                                e.broken |= !lost.is_empty();
                            }
                            for n in lost {
                                let msg = format!("`{n}` is not exported by {}", file_name(&to));
                                bad.push((p.clone(), Problem { line: i.line, msg }, None));
                            }
                            if i.kind == ImportKind::Worker {
                                let name = ["message".to_string()];
                                if f.posts {
                                    g.wire(p, &to, Wire::Event, &name);
                                }
                                if t.posts {
                                    g.wire(&to, p, Wire::Event, &name);
                                }
                            }
                            target = Some(to);
                        }
                        Some(Hit::Missing) if i.kind != ImportKind::Soft => {
                            bad.push((p.clone(), miss(), Some(i.spec.clone())));
                        }
                        _ => {}
                    }
                    origin.insert((p, &i.spec), target);
                }
            }
        }
    }

    crate::compiled::wire(&mut g, files, cfg, root, &mut bad);

    let mut emitters: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (p, f) in files {
        for e in &f.emits {
            emitters.entry(e).or_default().push(p);
        }
    }
    for (p, f) in files {
        for l in &f.listens {
            let names = std::slice::from_ref(&l.name);
            // A receiver imported from a known file narrows a match by name to a match by origin.
            let source = l.from.as_deref().map(|s| origin.get(&(p.as_str(), s)).cloned().flatten());
            if l.store {
                if let Some(Some(from)) = source {
                    g.wire(&from, p, Wire::Event, names);
                }
                continue;
            }
            let all = emitters.get(l.name.as_str()).cloned().unwrap_or_default();
            match source {
                // The receiver comes from an outside package, so its events do too.
                Some(None) => {}
                Some(Some(from)) if all.contains(&from.as_str()) => {
                    g.wire(&from, p, Wire::Event, names);
                }
                _ => {
                    for from in all {
                        g.wire(from, p, Wire::Event, names);
                    }
                }
            }
        }
    }

    // Requests to the project's own routes. Only a clear answer counts: the best fit, in one or two files.
    let served: Vec<(&str, &Vec<crate::http::Route>)> = files.iter().map(|(p, f)| (p.as_str(), &f.routes)).filter(|s| !s.1.is_empty()).collect();
    for (p, f) in files {
        for req in f.requests.iter().filter(|r| r.host.is_none()) {
            let (mut best, mut to) = (0, vec![]);
            for (file, routes) in &served {
                let fit = routes.iter().filter_map(|r| crate::http::fits(req, r)).max().unwrap_or(0);
                if fit > best {
                    (best, to) = (fit, vec![*file]);
                } else if fit == best && fit > 0 {
                    to.push(*file);
                }
            }
            if (best == 2 && to.len() <= 2) || (best == 1 && to.len() == 1) {
                for from in to {
                    g.wire(from, p, Wire::Api, &[req.label()]);
                }
            }
        }
    }

    for (file, problem, loose) in bad {
        if let Some(n) = g.nodes.get_mut(&file) {
            if !n.problems.contains(&problem) {
                n.problems.push(problem);
            }
            n.loose.extend(loose);
        }
    }
    g
}

/// `*` within a folder, `**` across folders.
fn glob(pat: &str, path: &str) -> bool {
    fn segs(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => segs(&p[1..], s) || (!s.is_empty() && segs(p, &s[1..])),
            (Some(a), Some(b)) => one(a, b) && segs(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn one(p: &str, s: &str) -> bool {
        match p.split_once('*') {
            None => p == s,
            Some((pre, post)) => {
                s.strip_prefix(pre).is_some_and(|r| r.char_indices().map(|c| c.0).chain([r.len()]).any(|i| one(post, &r[i..])))
            }
        }
    }
    segs(&pat.split('/').collect::<Vec<_>>(), &path.split('/').collect::<Vec<_>>())
}

/// Reads `file:line:col: error ..` lines (gcc, cargo short, eslint unix), `file(line,col): error ..` (tsc),
/// cargo's `error: ..` + `--> file:line:col`, and svelte-check's machine output.
pub fn parse_checker(root: &Path, out: &str) -> BTreeMap<String, Vec<Problem>> {
    let mut found: BTreeMap<String, Vec<Problem>> = BTreeMap::new();
    let mut pending: Option<String> = None;
    let mut add = |file: &str, line: usize, msg: &str| {
        let p = PathBuf::from(file.trim().trim_matches('"'));
        let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().trim_start_matches("./").replace('\\', "/");
        let problem = Problem { line, msg: msg.trim().chars().take(160).collect() };
        let list = found.entry(rel).or_default();
        if !list.contains(&problem) {
            list.push(problem);
        }
    };
    for l in out.lines() {
        let t = l.trim();
        if let Some(at) = t.strip_prefix("--> ") {
            let mut it = at.rsplitn(3, ':');
            let (_, line, file) = (it.next(), it.next(), it.next());
            if let (Some(msg), Some(line), Some(file)) = (pending.take(), line.and_then(|l| l.parse().ok()), file) {
                add(file, line, &msg);
            }
            continue;
        }
        if t.starts_with("error") {
            pending = t.split_once(": ").map(|x| x.1.to_string());
            continue;
        }
        if t.starts_with("warning") {
            pending = None;
        }
        if let Some((_, rest)) = t.split_once(" ERROR ") {
            // 1590680326283 ERROR "src/x.svelte" 3:5 "message"
            let mut q = rest.splitn(3, '"').skip(1);
            if let (Some(file), Some(rest)) = (q.next(), q.next()) {
                let (pos, msg) = rest.trim().split_once(' ').unwrap_or((rest, ""));
                if let Some(line) = pos.split(':').next().and_then(|l| l.parse().ok()) {
                    add(file, line, msg.trim_matches('"'));
                }
            }
            continue;
        }
        let Some((head, msg)) = t.split_once(": error").or_else(|| t.split_once(": Error")) else { continue };
        let head = head.trim_end_matches(')').replace(['(', ','], ":");
        let mut parts: Vec<&str> = head.split(':').collect();
        let nums = parts.iter().rev().take_while(|p| p.parse::<usize>().is_ok()).count().min(2);
        if nums == 0 {
            continue;
        }
        let line = parts[parts.len() - nums].parse().unwrap_or(1);
        parts.truncate(parts.len() - nums);
        add(&parts.join(":"), line, msg.trim_start_matches([':', ' ']));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::analyze;

    fn graph(files: &[(&str, &str)], configs: &[(&str, &str)]) -> Graph {
        let files: Files =
            files.iter().map(|(p, s)| (p.to_string(), Arc::new(analyze(Lang::of(Path::new(p)).unwrap(), s)))).collect();
        let mut cfg = Config::default();
        for (p, t) in configs {
            cfg.add(p, t);
        }
        build(Path::new("/nowhere"), &files, &cfg, &BTreeMap::new())
    }

    fn has(g: &Graph, from: &str, to: &str, kind: Wire) -> bool {
        g.edges.contains_key(&(from.into(), to.into(), kind))
    }

    #[test]
    fn web_imports_aliases_and_faults() {
        let g = graph(
            &[
                ("src/a.js", "import { b, nope } from './b';\nimport x from '@core/c.js?raw';\nimport './gone.js';\nimport 'react';"),
                ("src/b.ts", "export const b = 1;"),
                ("src/core/c.js", "export default 1;"),
                ("src/d.js", "import {y} from '~/b'; import z from '@core/zip';"),
            ],
            &[
                ("jsconfig.json", "{ // c\n \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"@core/*\": [\"src/core/*\"], } } }"),
                ("vite.config.js", "alias: {\n '~': fileURLToPath(new URL('./src', import.meta.url)),\n}"),
            ],
        );
        assert!(has(&g, "src/b.ts", "src/a.js", Wire::Import) && has(&g, "src/core/c.js", "src/a.js", Wire::Import));
        assert!(has(&g, "src/b.ts", "src/d.js", Wire::Import));
        let msgs: Vec<_> = g.nodes["src/a.js"].problems.iter().map(|p| (p.line, p.msg.as_str())).collect();
        assert_eq!(msgs, [(1, "`nope` is not exported by b.ts"), (3, "can't find `./gone.js`")]);
        assert_eq!(g.nodes["src/d.js"].problems.len(), 2);
    }

    #[test]
    fn listeners_find_their_emitter() {
        let g = graph(
            &[
                ("bus.js", "export const bus = {}; export const s = writable(0);"),
                ("a.js", "import { bus } from './bus'; bus.emit('open');"),
                ("b.js", "import { bus } from './bus'; bus.on('open', f);"),
                ("c.js", "import { Pane } from 'tweakpane'; Pane.on('open', f);"),
                ("d.svelte", "<script>import { s } from './bus'</script>{$s}"),
                ("w.js", "self.onmessage = () => postMessage(1)"),
                ("m.js", "const w = new Worker(new URL('./w.js', import.meta.url)); w.postMessage(1)"),
            ],
            &[],
        );
        assert!(has(&g, "a.js", "b.js", Wire::Event));
        assert!(!has(&g, "a.js", "c.js", Wire::Event));
        assert!(has(&g, "bus.js", "d.svelte", Wire::Event));
        assert!(has(&g, "m.js", "w.js", Wire::Event) && has(&g, "w.js", "m.js", Wire::Event));
    }

    #[test]
    fn rust_and_python() {
        let g = graph(
            &[
                ("app/src/main.rs", "mod a; mod gone; use core_lib::deep::X; fn main() { a::run() }"),
                ("app/src/a.rs", "mod inner; const S: &str = include_str!(\"../x.wgsl\"); pub fn run() {}"),
                ("app/x.wgsl", "fn f() {}"),
                ("app/src/a/inner.rs", "use super::run; use crate::a;"),
                ("core/src/lib.rs", "pub mod deep;"),
                ("core/src/deep/mod.rs", "pub struct X;"),
                ("py/main.py", "from pkg import thing\nfrom .lost import x\nimport numpy"),
                ("py/pkg/__init__.py", ""),
                ("py/pkg/thing.py", "def go(): pass"),
            ],
            &[("app/Cargo.toml", "[package]\nname = \"app\""), ("core/Cargo.toml", "[package]\nname = \"core-lib\"")],
        );
        for (a, b) in [
            ("app/src/a.rs", "app/src/main.rs"),
            ("app/src/a/inner.rs", "app/src/a.rs"),
            ("app/src/a.rs", "app/src/a/inner.rs"),
            ("core/src/deep/mod.rs", "app/src/main.rs"),
            ("app/x.wgsl", "app/src/a.rs"),
            ("py/pkg/thing.py", "py/main.py"),
        ] {
            assert!(has(&g, a, b, Wire::Import), "{a} → {b} in {:?}", g.edges.keys());
        }
        assert_eq!(g.nodes["app/src/main.rs"].problems[0].msg, "no file for `mod gone`");
        assert_eq!(g.nodes["py/main.py"].problems.len(), 1);
    }

    #[test]
    fn style_sheets() {
        let g = graph(
            &[
                ("src/main.js", "import './app.css';\nimport styles from './card.module.scss';\nimport './gone.css';\n"),
                ("src/app.css", "/* @import \"commented.css\"; */\n@import url(\"reset.css\") screen;\n@import 'https://fonts.x/a.css';\nbody { background: url(//cdn.x/a.png); }\n"),
                ("src/reset.css", "* { margin: 0 }\n"),
                ("src/commented.css", "a {}\n"),
                ("src/card.module.scss", "@use 'sass:math';\n@use 'styles/tokens' as t;\n@import 'mixins', 'nowhere';\n.card { color: t.$ink; }\n"),
                ("src/_mixins.scss", "@mixin m {}\n"),
                ("styles/tokens/_index.scss", "@forward 'colors';\n"),
                ("styles/tokens/_colors.scss", "$ink: #000;\n"),
                ("theme/site.less", "@import (reference) \"base\";\n// @import \"commented\";\n"),
                ("theme/base.less", "@a: 1;\n"),
            ],
            &[],
        );
        assert!(has(&g, "src/app.css", "src/main.js", Wire::Import) && has(&g, "src/card.module.scss", "src/main.js", Wire::Import));
        assert!(has(&g, "src/reset.css", "src/app.css", Wire::Import) && !has(&g, "src/commented.css", "src/app.css", Wire::Import));
        assert!(has(&g, "src/_mixins.scss", "src/card.module.scss", Wire::Import), "a partial");
        assert!(has(&g, "styles/tokens/_index.scss", "src/card.module.scss", Wire::Import), "from a folder above, through its index");
        assert!(has(&g, "styles/tokens/_colors.scss", "styles/tokens/_index.scss", Wire::Import));
        assert!(has(&g, "theme/base.less", "theme/site.less", Wire::Import));
        let red: Vec<&str> = g.nodes.iter().flat_map(|n| n.1.problems.iter().map(|p| p.msg.as_str())).collect();
        assert_eq!(red, ["can't find `./gone.css`"], "only code's own missing import; a style sheet's miss proves nothing");
    }

    #[test]
    fn compiled_languages() {
        let g = graph(
            &[
                ("app/main.go", "package main\nimport (\n\"example.com/app/util\"\n\"example.com/app/gone\"\n\"github.com/x/y\"\n)\nfunc main() { util.Clean(); helper() }"),
                ("app/help.go", "package main\nfunc helper() {}"),
                ("util/clean.go", "package util\nfunc Clean() {}"),
                ("util/other.go", "package util\nfunc Other() {}"),
                ("src/a.c", "#include \"a.h\"\n#include \"lib/b.h\"\n#include <stdio.h>\nint main() { return 0; }"),
                ("src/a.h", "int f(void);"),
                ("include/lib/b.h", "int g(void);"),
                ("third/libc/stdio.h", "int printf(const char *, ...);"),
                ("Models/User.cs", "namespace App.Models { public class User {} }"),
                ("Thing.cs", "namespace App;\npublic class Thing {}"),
                ("Services/Svc.cs", "using App.Models;\nnamespace App.Services;\nclass Svc { User u; Thing t; }"),
                ("com/x/A.java", "package com.x;\npublic class A {}"),
                ("com/x/C.java", "package com.x;\nclass C { A a; }"),
                ("com/y/B.java", "package com.y;\nimport com.x.A;\nclass B { A a; }"),
            ],
            &[("go.mod", "module example.com/app // import \"example.com/app\"\n\ngo 1.22\n")],
        );
        assert!(has(&g, "util/clean.go", "app/main.go", Wire::Import) && !has(&g, "util/other.go", "app/main.go", Wire::Import));
        assert!(has(&g, "app/help.go", "app/main.go", Wire::Import), "a package's files see each other");
        let red: Vec<&str> = g.nodes["app/main.go"].problems.iter().map(|p| p.msg.as_str()).collect();
        assert_eq!(red, ["can't find package `example.com/app/gone`"], "its own module's, not an outside one");
        assert!(has(&g, "src/a.h", "src/a.c", Wire::Import) && has(&g, "include/lib/b.h", "src/a.c", Wire::Import));
        assert!(!has(&g, "third/libc/stdio.h", "src/a.c", Wire::Import), "<stdio.h> is the system's, not any file of that name");
        assert!(has(&g, "Models/User.cs", "Services/Svc.cs", Wire::Import) && has(&g, "Thing.cs", "Services/Svc.cs", Wire::Import));
        assert!(has(&g, "com/x/A.java", "com/y/B.java", Wire::Import) && has(&g, "com/x/A.java", "com/x/C.java", Wire::Import));
        assert!(g.nodes.values().all(|n| n.problems.is_empty() || n.facts.lang == Lang::Go), "no red in C, C# or Java");

        let g = graph(
            &[
                ("src/Models/User.php", "<?php\nnamespace App\\Models;\nclass User {}"),
                ("src/Http/Ctrl.php", "<?php\nnamespace App\\Http;\nuse App\\Models\\User;\nrequire __DIR__ . '/../helpers.php';\nclass Ctrl { function f(User $u) {} }"),
                ("src/helpers.php", "<?php\nfunction h() {}"),
                ("lib/shop.rb", "require 'shop/cart'\nrequire_relative 'shop/price'\nmodule Shop; end"),
                ("lib/shop/cart.rb", "class Cart; def total; Price.new; end; end"),
                ("lib/shop/price.rb", "class Price; end"),
                ("a/Util.kt", "package a\nfun helper() = 1"),
                ("b/Main.kt", "package b\nimport a.helper\nfun main() { helper() }"),
                ("Sources/Net/Session.swift", "final class Session {}"),
                ("Sources/Net/Request.swift", "struct Request { let s: Session }"),
                ("x/A.scala", "package x\nclass A"),
                ("y/B.scala", "package y\nimport x.{A, Other}\nclass B(a: A)"),
            ],
            &[],
        );
        assert!(has(&g, "src/Models/User.php", "src/Http/Ctrl.php", Wire::Import) && has(&g, "src/helpers.php", "src/Http/Ctrl.php", Wire::Import));
        assert!(has(&g, "lib/shop/cart.rb", "lib/shop.rb", Wire::Import) && has(&g, "lib/shop/price.rb", "lib/shop.rb", Wire::Import));
        assert!(has(&g, "lib/shop/price.rb", "lib/shop/cart.rb", Wire::Import), "a Ruby constant from the file that declares it");
        assert!(has(&g, "a/Util.kt", "b/Main.kt", Wire::Import) && has(&g, "Sources/Net/Session.swift", "Sources/Net/Request.swift", Wire::Import));
        assert!(has(&g, "x/A.scala", "y/B.scala", Wire::Import));
        assert!(g.nodes.values().all(|n| n.problems.is_empty()), "{:?}", g.nodes.iter().filter(|n| !n.1.problems.is_empty()).map(|n| (n.0, &n.1.problems)).collect::<Vec<_>>());
    }

    #[test]
    fn checker_formats() {
        let out = "src/a.rs:3:5: error[E0308]: mismatched\nsrc/b.ts(7,2): error TS2322: bad\n\
                   error[E0425]: not found\n  --> src/c.rs:9:1\nwarning: x\n --> src/d.rs:1:1\n1 ERROR \"e.svelte\" 4:1 \"no\"";
        let f = parse_checker(Path::new("/r"), out);
        let got: Vec<_> = f.iter().map(|(k, v)| (k.as_str(), v[0].line)).collect();
        assert_eq!(got, [("e.svelte", 4), ("src/a.rs", 3), ("src/b.ts", 7), ("src/c.rs", 9)]);
    }

    #[test]
    fn globs() {
        assert!(glob("src/*/a*.js", "src/x/abc.js") && glob("src/**/z.js", "src/a/b/z.js") && !glob("src/*.js", "src/a/b.js"));
    }
}
