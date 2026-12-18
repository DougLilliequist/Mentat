//! Functions and the calls between them. A file's level shows its functions as devices, wired from the
//! function that is called to the one that calls it, as files are wired from provider to user.
//!
//! A function's path is its file's path, `/`, and its name, so the file is a folder of functions and the
//! scene, the tree and the cords work on them unchanged. A cord that might be wrong is left out: a call on
//! a value is only linked when one method in reach has that name.

use crate::lang::{Facts, Lang};
use crate::resolve::{EdgeInfo, Graph, NodeInfo, Wire, file_name};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use tree_sitter::Node;

#[derive(Debug, Clone, PartialEq)]
pub struct Func {
    /// Unique in its file: `render`, `App.render`, `Scene::sync`.
    pub id: String,
    pub name: String,
    /// The class, impl or trait it belongs to.
    pub owner: Option<String>,
    /// Lines, counted from 0, both ends included.
    pub first: usize,
    pub last: usize,
    pub calls: Vec<Call>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    /// What it is called on: `self`, `this`, a type, a module or a variable by name, `""` for any other
    /// value, and `None` for a plain call.
    pub on: Option<String>,
    /// The name nearest the method on the way to it: `scene` in `self.scene.step()`, which may name its type.
    pub hint: String,
    /// Counted from 0.
    pub line: usize,
}

/// Names so common on built-in values that a project method of the same name says nothing.
const COMMON: &[&str] = &[
    "map", "filter", "forEach", "reduce", "some", "every", "find", "findIndex", "includes", "indexOf", "push", "pop", "shift", "unshift",
    "slice", "splice", "concat", "join", "split", "replace", "trim", "keys", "values", "entries", "get", "set", "has", "delete", "clear",
    "add", "then", "catch", "finally", "call", "apply", "bind", "toString", "valueOf", "next", "len", "is_empty", "iter", "iter_mut",
    "into_iter", "clone", "into", "from", "unwrap", "unwrap_or", "unwrap_or_default", "unwrap_or_else", "expect", "ok", "err", "map_or",
    "and_then", "or_else", "as_ref", "as_mut", "as_str", "to_string", "to_owned", "collect", "insert", "remove", "contains", "extend",
    "sort", "sort_by", "min", "max", "abs", "lock", "send", "recv", "write", "read", "copy", "fill", "sum", "count", "rev", "zip", "take",
    "skip", "chain", "first", "last", "any", "all", "position", "retain", "entry", "or_default", "or_insert", "is_some", "is_none",
    "is_ok", "is_err", "filter_map", "flat_map", "cloned", "copied", "enumerate", "parse", "fmt", "eq", "cmp", "hash", "default",
];

const FUNCTIONS: &[&str] = &["arrow_function", "function_expression", "function", "generator_function"];

pub fn extract(root: Node, src: &str, lang: Lang) -> Vec<Func> {
    let rust = match lang {
        Lang::Rust => true,
        Lang::Js | Lang::Ts | Lang::Tsx | Lang::Svelte => false,
        Lang::Python | Lang::Shader => return vec![],
    };
    let mut p = Pick { src, rust, funcs: vec![] };
    p.walk(root, None, None);
    // The same name twice in one file (trait impls, overloads): the later ones by number.
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for f in &mut p.funcs {
        let n = seen.entry(f.id.clone()).or_default();
        *n += 1;
        if *n > 1 {
            f.id = format!("{} {n}", f.id);
        }
    }
    p.funcs
}

struct Pick<'a> {
    src: &'a str,
    rust: bool,
    funcs: Vec<Func>,
}

impl<'a> Pick<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    /// `owner` is the class or impl around `n`, and `cur` the function whose body it is in.
    fn walk(&mut self, n: Node, owner: Option<&str>, cur: Option<usize>) {
        let mut owner = owner.map(String::from);
        let mut cur = cur;
        if cur.is_none() {
            if let Some(o) = self.owner_of(n) {
                owner = Some(o);
            }
            if let Some(name) = self.defines(n) {
                // A getter and its setter are two functions of one name.
                let mut c = n.walk();
                let access = n.children(&mut c).find(|c| matches!(c.kind(), "get" | "set")).map(|c| format!("{} ", c.kind())).unwrap_or_default();
                let id = match &owner {
                    Some(o) => format!("{o}{}{access}{name}", if self.rust { "::" } else { "." }),
                    None => format!("{access}{name}"),
                };
                self.funcs.push(Func { id, name, owner: owner.clone(), first: n.start_position().row, last: n.end_position().row, calls: vec![] });
                cur = Some(self.funcs.len() - 1);
            }
        }
        if let Some(k) = cur
            && let Some(c) = self.call(n)
        {
            self.funcs[k].calls.push(c);
        }
        // Tests call everything, and are not what the code does.
        if self.rust && n.kind() == "mod_item" && n.child_by_field_name("name").is_some_and(|m| matches!(self.text(m), "tests" | "test")) {
            return;
        }
        let mut c = n.walk();
        for child in n.named_children(&mut c) {
            self.walk(child, owner.as_deref(), cur);
        }
    }

    fn owner_of(&self, n: Node) -> Option<String> {
        let name = match (self.rust, n.kind()) {
            (false, "class_declaration" | "class" | "abstract_class_declaration") => n.child_by_field_name("name")?,
            (true, "impl_item") => n.child_by_field_name("type")?,
            (true, "trait_item") => n.child_by_field_name("name")?,
            _ => return None,
        };
        Some(bare_type(self.text(name)))
    }

    fn defines(&self, n: Node) -> Option<String> {
        let name = match (self.rust, n.kind()) {
            (true, "function_item") => n.child_by_field_name("name")?,
            (false, "function_declaration" | "generator_function_declaration" | "method_definition") => n.child_by_field_name("name")?,
            (false, "variable_declarator" | "public_field_definition" | "field_definition") => {
                let value = n.child_by_field_name("value")?;
                if !FUNCTIONS.contains(&value.kind()) {
                    return None;
                }
                let name = n.child_by_field_name("name").or_else(|| n.child_by_field_name("property"))?;
                if !matches!(name.kind(), "identifier" | "property_identifier" | "private_property_identifier") {
                    return None;
                }
                name
            }
            _ => return None,
        };
        Some(self.text(name).to_string())
    }

    fn call(&self, n: Node) -> Option<Call> {
        let line = n.start_position().row;
        let call = |name: &str, on: Option<(String, String)>| {
            let (on, hint) = on.map_or((None, String::new()), |(o, h)| (Some(o), h));
            Some(Call { name: name.into(), on, hint, line })
        };
        match n.kind() {
            "new_expression" => {
                let c = n.child_by_field_name("constructor")?;
                (c.kind() == "identifier").then(|| Call { name: "constructor".into(), on: Some(self.text(c).into()), hint: String::new(), line })
            }
            "call_expression" => {
                let mut f = n.child_by_field_name("function")?;
                if f.kind() == "generic_function" {
                    f = f.child_by_field_name("function")?;
                }
                match f.kind() {
                    "identifier" => call(self.text(f), None),
                    "member_expression" => call(self.text(f.child_by_field_name("property")?), Some(self.receiver(f.child_by_field_name("object")?))),
                    "field_expression" => call(self.text(f.child_by_field_name("field")?), Some(self.receiver(f.child_by_field_name("value")?))),
                    "scoped_identifier" => {
                        let path = f.child_by_field_name("path").map(|p| self.text(p)).unwrap_or("");
                        let last = path.rsplit("::").next().unwrap_or("");
                        call(self.text(f.child_by_field_name("name")?), Some((bare_type(last), String::new())))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A name when the receiver is one, `""` for any other value; and the hint.
    fn receiver(&self, n: Node) -> (String, String) {
        match n.kind() {
            "identifier" | "this" | "self" | "type_identifier" => (self.text(n).into(), self.text(n).into()),
            "member_expression" => (String::new(), n.child_by_field_name("property").map(|p| self.text(p).into()).unwrap_or_default()),
            "field_expression" => (String::new(), n.child_by_field_name("field").map(|p| self.text(p).into()).unwrap_or_default()),
            _ => (String::new(), String::new()),
        }
    }
}

/// `Foo<T>` and `crate::a::Foo` are `Foo`.
fn bare_type(t: &str) -> String {
    let t = t.split('<').next().unwrap_or(t).trim();
    t.rsplit("::").next().unwrap_or(t).to_string()
}

fn stem(p: &str) -> &str {
    let name = file_name(p);
    match name.split('.').next() {
        // `mod.rs` and `index.js` stand for their folder.
        Some("mod" | "index") => file_name(crate::resolve::parent(p)),
        Some(s) => s,
        None => name,
    }
}

/// A function's path, which is also its device's id.
pub fn path(file: &str, f: &Func) -> String {
    // A slash would make it a folder.
    format!("{file}/{}", f.id.replace('/', "\u{2215}"))
}

/// Files that only pass on what others export, as `index.js` and `mod.rs` often do.
fn passes_on(g: &Graph, p: &str) -> bool {
    g.nodes.get(p).is_some_and(|n| n.facts.funcs.is_empty() && !n.facts.imports.is_empty())
}

/// Import wires by the file at either end, made once for a level.
struct Wires<'g> {
    into: HashMap<&'g str, Vec<(&'g str, &'g EdgeInfo)>>,
    out_of: HashMap<&'g str, Vec<&'g str>>,
}

impl<'g> Wires<'g> {
    fn new(g: &'g Graph) -> Self {
        let mut w = Wires { into: HashMap::new(), out_of: HashMap::new() };
        for (k, e) in g.edges.iter().filter(|e| e.0.2 == Wire::Import) {
            w.into.entry(k.1.as_str()).or_default().push((k.0.as_str(), e));
            w.out_of.entry(k.0.as_str()).or_default().push(k.1.as_str());
        }
        w
    }

    /// What `x` imports, through files that only pass it on, with the names on each wire.
    fn providers(&self, g: &Graph, x: &'g str) -> Vec<(&'g str, &'g EdgeInfo)> {
        let (mut out, mut next, mut seen) = (vec![], vec![x], BTreeSet::new());
        while let Some(at) = next.pop() {
            for &(p, e) in self.into.get(at).into_iter().flatten() {
                if seen.insert(p) && seen.len() < 200 {
                    out.push((p, e));
                    if passes_on(g, p) {
                        next.push(p);
                    }
                }
            }
        }
        out
    }

    /// The files that import `file`, through files that only pass it on.
    fn users(&self, g: &Graph, file: &'g str) -> Vec<&'g str> {
        let (mut out, mut next, mut seen) = (vec![], vec![file], BTreeSet::new());
        while let Some(at) = next.pop() {
            for &u in self.out_of.get(at).into_iter().flatten() {
                if seen.insert(u) && seen.len() < 400 {
                    out.push(u);
                    if passes_on(g, u) {
                        next.push(u);
                    }
                }
            }
        }
        out
    }
}

/// The functions of `file`, those elsewhere that call them or that they call, and the calls between them.
pub fn level<'g>(g: &'g Graph, file: &'g str) -> Graph {
    let funcs = |p: &str| g.nodes.get(p).map_or(&[][..], |n| n.facts.funcs.as_slice());
    let wires = Wires::new(g);
    let users = wires.users(g, file);
    let mut out = Graph::default();
    let add = |out: &mut Graph, p: &str, f: &Func| {
        out.nodes.entry(path(p, f)).or_insert_with(|| node(g, p, f));
    };
    for f in funcs(file) {
        add(&mut out, file, f);
    }
    // From elsewhere, only a call by one of these names can reach this file.
    let mine: HashSet<&str> = funcs(file).iter().map(|f| f.name.as_str()).collect();
    for x in std::iter::once(file).chain(users) {
        let near = wires.providers(g, x);
        for caller in funcs(x) {
            for c in caller.calls.iter().filter(|c| x == file || mine.contains(c.name.as_str())) {
                let Some((y, callee)) = resolve(&funcs, x, caller, c, &near) else { continue };
                if (x != file && y != file) || (x == y && callee.id == caller.id) {
                    continue;
                }
                add(&mut out, x, caller);
                add(&mut out, y, callee);
                let e = out.edges.entry((path(y, callee), path(x, caller), Wire::Import)).or_default();
                if !e.names.contains(&c.name) {
                    e.names.push(c.name.clone());
                }
            }
        }
    }
    out
}

/// Where `c`, made in `caller` of file `x`, goes; `near` are the files `x` imports, with what it imports.
fn resolve<'g>(funcs: &impl Fn(&str) -> &'g [Func], x: &'g str, caller: &Func, c: &Call, near: &[(&'g str, &EdgeInfo)]) -> Option<(&'g str, &'g Func)> {
    let reach = || std::iter::once(x).chain(near.iter().map(|n| n.0));
    let named = |p: &'g str, owner: Option<&str>| funcs(p).iter().find(|f| f.name == c.name && f.owner.as_deref() == owner).map(|f| (p, f));
    // One method of that name in reach, or one whose type the hint names, or nothing.
    let method = || {
        if COMMON.contains(&c.name.as_str()) {
            return None;
        }
        let all: Vec<_> = reach().flat_map(|p| funcs(p).iter().filter(|f| f.name == c.name && f.owner.is_some()).map(move |f| (p, f))).collect();
        let squash = |s: &str| s.replace('_', "").to_lowercase();
        let named: Vec<_> = all.iter().filter(|(_, f)| f.owner.as_deref().is_some_and(|o| !c.hint.is_empty() && squash(o) == squash(&c.hint))).collect();
        match (all.as_slice(), named.as_slice()) {
            ([one], _) => Some(*one),
            (_, [one]) => Some(**one),
            _ => None,
        }
    };
    match c.on.as_deref() {
        Some("self" | "this" | "Self") => named(x, caller.owner.as_deref()),
        None => named(x, None).or_else(|| near.iter().filter(|n| n.1.names.contains(&c.name)).find_map(|n| named(n.0, None))),
        Some("") => method(),
        Some(t) => reach()
            .find_map(|p| named(p, Some(t)))
            .or_else(|| near.iter().filter(|n| stem(n.0) == t).find_map(|n| named(n.0, None)))
            // A variable by name.
            .or_else(|| if t.starts_with(char::is_lowercase) { method() } else { None }),
    }
}

/// A function's device: its lines of the file, with the faults on them.
fn node(g: &Graph, file: &str, f: &Func) -> NodeInfo {
    let n = &g.nodes[file];
    let lines = &n.facts.lines;
    let last = f.last.min(lines.len().saturating_sub(1));
    let facts = Facts {
        lang: n.facts.lang,
        lines: lines.get(f.first..=last).map(|l| l.to_vec()).unwrap_or_default(),
        start: f.first,
        ..Facts::empty(n.facts.lang)
    };
    let problems = n.problems.iter().filter(|q| (f.first + 1..=last + 1).contains(&q.line)).map(|q| crate::lang::Problem { line: q.line - f.first, msg: q.msg.clone() }).collect();
    NodeInfo { facts: Arc::new(facts), problems, loose: vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::analyze;
    use crate::resolve::NodeInfo;

    fn ids(lang: Lang, src: &str) -> Vec<(String, Vec<String>)> {
        let f = analyze(lang, src);
        f.funcs.iter().map(|f| (f.id.clone(), f.calls.iter().map(|c| format!("{}{}", c.on.as_ref().map(|o| format!("{o}.")).unwrap_or_default(), c.name)).collect())).collect()
    }

    #[test]
    fn web_functions() {
        let src = "import { gpu } from './gpu.js';\n\
            export function draw(a) { const inner = () => blur(a); return inner(); }\n\
            const blur = (x) => gpu(x);\n\
            class Scene {\n  constructor() { this.items = []; }\n  render() { this.step(); this.items.map(i => i.draw()); new Scene(); }\n  step = () => { draw(1); };\n}\n\
            draw(0);";
        let got = ids(Lang::Js, src);
        assert_eq!(
            got,
            [
                ("draw".into(), vec!["blur".into(), "inner".into()]),
                ("blur".into(), vec!["gpu".into()]),
                ("Scene.constructor".into(), vec![]),
                ("Scene.render".into(), vec!["this.step".into(), ".map".into(), "i.draw".into(), "Scene.constructor".into()]),
                ("Scene.step".into(), vec!["draw".into()]),
            ]
        );
    }

    #[test]
    fn rust_functions() {
        let src = "use crate::layout;\nstruct A;\nimpl<T> Foo<T> for A {\n    fn new() -> Self { Self::make(); layout::snap(1) }\n    fn make() {}\n    fn go(&self) { self.make(); self.scene.step(); helper(); }\n}\nfn helper() { A::new(); }\nmod tests { fn t() { helper(); } }";
        assert_eq!(
            ids(Lang::Rust, src),
            [
                ("A::new".into(), vec!["Self.make".into(), "layout.snap".into()]),
                ("A::make".into(), vec![]),
                ("A::go".into(), vec!["self.make".into(), ".step".into(), "helper".into()]),
                ("helper".into(), vec!["A.new".into()]),
            ]
        );
    }

    fn graph(files: &[(&str, &str)], edges: &[(&str, &str, &[&str])]) -> Graph {
        let mut g = Graph::default();
        for (p, src) in files {
            let lang = Lang::of(std::path::Path::new(p)).unwrap();
            g.nodes.insert(p.to_string(), NodeInfo { facts: Arc::new(analyze(lang, src)), problems: vec![], loose: vec![] });
        }
        for (a, b, names) in edges {
            g.edges.insert((a.to_string(), b.to_string(), Wire::Import), EdgeInfo { names: names.iter().map(|n| n.to_string()).collect(), broken: false });
        }
        g
    }

    fn wires(g: &Graph) -> Vec<String> {
        g.edges.keys().map(|k| format!("{} -> {}", k.0, k.1)).collect()
    }

    #[test]
    fn calls_between_files() {
        let g = graph(
            &[
                ("gpu.js", "export function gpu() {}\nexport class Pass { run() {} }\nexport function unused() {}"),
                ("draw.js", "import { gpu, Pass } from './gpu.js';\nexport function draw(p) { gpu(); p.run(); [].map(x => x); }\nfunction local() { draw(); }"),
                ("main.js", "import { draw } from './draw.js';\nfunction main() { draw(); }"),
                ("other.js", "function draw() {}\nfunction lone() { draw(); }"),
            ],
            &[("gpu.js", "draw.js", &["gpu", "Pass"]), ("draw.js", "main.js", &["draw"])],
        );
        let l = level(&g, "draw.js");
        assert_eq!(wires(&l), ["draw.js/draw -> draw.js/local", "draw.js/draw -> main.js/main", "gpu.js/Pass.run -> draw.js/draw", "gpu.js/gpu -> draw.js/draw"]);
        assert!(!l.nodes.contains_key("gpu.js/unused") && !l.nodes.contains_key("other.js/draw"), "only what has to do with it");
        let n = &l.nodes["draw.js/local"];
        assert_eq!((n.facts.start, n.facts.lines.len(), n.facts.lines[0].text.as_str()), (2, 1, "function local() { draw(); }"));
    }

    #[test]
    fn rust_paths_and_methods() {
        let g = graph(
            &[
                ("src/layout.rs", "pub fn snap() {}\npub struct Grid;\nimpl Grid { pub fn new() -> Self { Grid } pub fn place(&self) {} }"),
                ("src/scene.rs", "use crate::layout::{self, Grid};\nstruct Scene { g: Grid }\nimpl Scene {\n fn sync(&self) { layout::snap(); let g = Grid::new(); g.place(); self.g.place(); self.tidy(); x.len(); }\n fn tidy(&self) {}\n}"),
            ],
            &[("src/layout.rs", "src/scene.rs", &["layout", "Grid"])],
        );
        let l = level(&g, "src/scene.rs");
        assert_eq!(wires(&l), ["src/layout.rs/Grid::new -> src/scene.rs/Scene::sync", "src/layout.rs/Grid::place -> src/scene.rs/Scene::sync", "src/layout.rs/snap -> src/scene.rs/Scene::sync", "src/scene.rs/Scene::tidy -> src/scene.rs/Scene::sync"]);
    }
}
