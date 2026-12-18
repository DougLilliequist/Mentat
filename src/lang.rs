//! One file in, its facts out: what it imports, exports, emits and listens
//! to, and whether it parses. No knowledge of other files (see `resolve`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tree_sitter::{Node, Parser, Range};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Js,
    Ts,
    Tsx,
    Svelte,
    Rust,
    Python,
    Shader,
}

impl Lang {
    pub fn of(path: &Path) -> Option<Lang> {
        Some(match path.extension()?.to_str()? {
            "js" | "mjs" | "cjs" | "jsx" => Lang::Js,
            "ts" | "mts" | "cts" => Lang::Ts,
            "tsx" => Lang::Tsx,
            "svelte" => Lang::Svelte,
            "rs" => Lang::Rust,
            "py" => Lang::Python,
            "wgsl" | "glsl" | "vert" | "frag" | "comp" | "hlsl" | "metal" => Lang::Shader,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Lang::Js => "JS",
            Lang::Ts | Lang::Tsx => "TS",
            Lang::Svelte => "Svelte",
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::Shader => "Shader",
        }
    }

    pub fn is_web(self) -> bool {
        matches!(self, Lang::Js | Lang::Ts | Lang::Tsx | Lang::Svelte)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImportKind {
    /// A module specifier, resolved against the importing file.
    Module,
    /// `new Worker(new URL(..))`: also carries messages both ways.
    Worker,
    /// A reference that is worth a wire but never an error (globs, asset URLs, shader includes).
    Soft,
    /// Rust `include_str!(..)`, relative to the file.
    Asset,
    /// Rust `mod foo;`.
    Mod,
    /// A Rust path, or a Python module in dotted form.
    Path,
}

#[derive(Clone, Debug)]
pub struct Import {
    pub spec: String,
    pub names: Vec<String>,
    pub kind: ImportKind,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct Listen {
    pub name: String,
    /// The import specifier the receiver came from, when it came from one.
    pub from: Option<String>,
    /// A store subscription: the event is the binding itself, so `from` alone decides the emitter.
    pub store: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// 1-based.
    pub line: usize,
    pub msg: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Text,
    Key,
    Str,
    Comment,
}

#[derive(Debug)]
pub struct Facts {
    pub lang: Lang,
    pub lines: Vec<Line>,
    pub exports: Vec<String>,
    /// Exports can't be listed (`export *`, CommonJS, odd patterns), so never call one missing.
    pub open_exports: bool,
    pub imports: Vec<Import>,
    pub emits: BTreeSet<String>,
    pub listens: Vec<Listen>,
    /// Calls `postMessage`.
    pub posts: bool,
    pub problems: Vec<Problem>,
    /// Its functions, with the calls each makes.
    pub funcs: Vec<crate::calls::Func>,
    /// Where `lines` start in the file: 0, or a function's first line.
    pub start: usize,
}

impl Facts {
    pub fn empty(lang: Lang) -> Self {
        Facts {
            lang,
            lines: vec![],
            exports: vec![],
            open_exports: false,
            imports: vec![],
            emits: BTreeSet::new(),
            listens: vec![],
            posts: false,
            problems: vec![],
            funcs: vec![],
            start: 0,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Line {
    pub text: String,
    /// Byte ranges into `text`, in order and covering it.
    pub spans: Vec<(usize, usize, Tok)>,
    pub indent: usize,
    pub cols: usize,
}

pub fn analyze(lang: Lang, src: &str) -> Facts {
    let mut w = Walk {
        src,
        lang,
        exports: vec![],
        open_exports: false,
        imports: vec![],
        emits: BTreeSet::new(),
        listens: vec![],
        posts: false,
        problems: vec![],
        bindings: BTreeMap::new(),
        stores: BTreeSet::new(),
        rust_paths: BTreeSet::new(),
        funcs: vec![],
    };
    match lang {
        Lang::Shader => w.shader(),
        Lang::Svelte => {
            let blocks = script_blocks(src);
            // A component is its own default export; its script's exports are props or module exports.
            w.open_exports = true;
            if !blocks.is_empty() {
                w.parse(&blocks);
            }
            w.svelte_template(&blocks);
            w.exports = vec!["default".into()];
        }
        _ => w.parse(&[]),
    }
    w.finish();
    let Walk { exports, open_exports, imports, emits, listens, posts, problems, funcs, .. } = w;
    Facts { lang, lines: highlight(lang, src), exports, open_exports, imports, emits, listens, posts, problems, funcs, start: 0 }
}

struct Walk<'a> {
    src: &'a str,
    lang: Lang,
    exports: Vec<String>,
    open_exports: bool,
    imports: Vec<Import>,
    emits: BTreeSet<String>,
    listens: Vec<Listen>,
    posts: bool,
    problems: Vec<Problem>,
    /// Local name → specifier it was imported from.
    bindings: BTreeMap<String, String>,
    /// Receivers of `.subscribe(..)`, matched with `bindings` at the end.
    stores: BTreeSet<String>,
    rust_paths: BTreeSet<String>,
    funcs: Vec<crate::calls::Func>,
}

const EMIT: &[&str] = &["emit", "trigger", "publish", "fire", "dispatch"];
const LISTEN: &[&str] = &["on", "once", "addListener", "addEventListener", "subscribe", "listen"];

impl<'a> Walk<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn parse(&mut self, ranges: &[Range]) {
        let mut p = Parser::new();
        let language = match self.lang {
            Lang::Js => tree_sitter_javascript::LANGUAGE,
            Lang::Ts | Lang::Svelte => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
            Lang::Rust => tree_sitter_rust::LANGUAGE,
            Lang::Python => tree_sitter_python::LANGUAGE,
            Lang::Shader => return,
        };
        if p.set_language(&language.into()).is_err() || p.set_included_ranges(ranges).is_err() {
            return;
        }
        let Some(tree) = p.parse(self.src, None) else { return };
        let root = tree.root_node();
        if root.has_error() {
            self.syntax(root);
        }
        self.visit(root, 0);
        self.funcs = crate::calls::extract(root, self.src, self.lang);
    }

    /// The outermost error is often the whole file, so report the deepest place parsing went wrong.
    fn syntax(&mut self, root: Node) {
        let mut stack = vec![root];
        let mut first: Option<(usize, String)> = None;
        while let Some(n) = stack.pop() {
            let line = n.start_position().row + 1;
            let hit = if n.is_missing() {
                Some(format!("missing `{}`", n.kind()))
            } else if n.is_error() {
                let t = self.text(n).trim().lines().next().unwrap_or("").chars().take(32).collect::<String>();
                Some(if t.is_empty() { "syntax error".into() } else { format!("syntax error near `{t}`") })
            } else {
                None
            };
            if let Some(msg) = hit
                && first.as_ref().is_none_or(|f| line >= f.0)
            {
                first = Some((line, msg));
            }
            for i in 0..n.child_count() {
                if let Some(c) = n.child(i)
                    && (c.has_error() || c.is_missing())
                {
                    stack.push(c);
                }
            }
        }
        if let Some((line, msg)) = first {
            self.problems.push(Problem { line, msg });
        }
    }

    /// `depth` counts the inline Rust modules around the node.
    fn visit(&mut self, n: Node<'_>, depth: usize) {
        let mut depth = depth;
        match self.lang {
            Lang::Rust => {
                if !self.rust(n, depth) {
                    return;
                }
                if n.kind() == "mod_item" {
                    depth += 1;
                }
            }
            Lang::Python => self.python(n),
            _ => self.web(n),
        }
        let mut c = n.walk();
        for child in n.named_children(&mut c) {
            self.visit(child, depth);
        }
    }

    fn import(&mut self, n: Node, spec: &str, names: Vec<String>, kind: ImportKind) {
        self.imports.push(Import { spec: spec.into(), names, kind, line: n.start_position().row + 1 });
    }

    /// A string literal's content, or a constant like `EVENTS.OPEN` as written.
    fn literal(&self, n: Node) -> Option<String> {
        match n.kind() {
            "string" | "string_literal" | "template_string" => {
                let t = self.text(n);
                if n.kind() == "template_string" && t.contains("${") {
                    return None;
                }
                Some(t.trim_matches(|c| matches!(c, '"' | '\'' | '`')).to_string())
            }
            "member_expression" | "attribute" => {
                let t = self.text(n);
                let last = t.rsplit('.').next()?;
                (last.len() > 1 && last.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()))
                    .then(|| t.to_string())
            }
            _ => None,
        }
        .filter(|s| !s.is_empty() && s.len() < 80)
    }

    fn root_ident(&self, mut n: Node) -> String {
        while let Some(o) = n.child_by_field_name("object").or_else(|| n.child_by_field_name("value")) {
            n = o;
        }
        self.text(n).to_string()
    }

    fn event_call(&mut self, method: &str, recv: Option<Node>, args: Node) {
        let first = args.named_child(0);
        let name = first.and_then(|a| self.literal(a));
        if EMIT.contains(&method) {
            if let Some(name) = name {
                self.emits.insert(name);
            }
        } else if LISTEN.contains(&method) {
            let root = recv.map(|r| self.root_ident(r));
            match name {
                Some(name) => {
                    // The specifier is filled in by `finish`, when every binding is known.
                    self.listens.push(Listen { name, from: root, store: false });
                }
                None if method == "subscribe" => {
                    self.stores.extend(root);
                }
                None => {}
            }
        }
    }

    fn web(&mut self, n: Node) {
        match n.kind() {
            "import_statement" => {
                let Some(src) = n.child_by_field_name("source") else { return };
                let spec = self.literal(src).unwrap_or_default();
                let mut names = vec![];
                let mut c = n.walk();
                for clause in n.named_children(&mut c).filter(|c| c.kind() == "import_clause") {
                    let mut c = clause.walk();
                    for part in clause.named_children(&mut c) {
                        match part.kind() {
                            "identifier" => {
                                names.push("default".to_string());
                                self.bindings.insert(self.text(part).into(), spec.clone());
                            }
                            "namespace_import" => {
                                if let Some(id) = part.named_child(0) {
                                    self.bindings.insert(self.text(id).into(), spec.clone());
                                }
                            }
                            "named_imports" => {
                                let mut c = part.walk();
                                for s in part.named_children(&mut c) {
                                    let Some(name) = s.child_by_field_name("name") else { continue };
                                    let local = s.child_by_field_name("alias").unwrap_or(name);
                                    names.push(self.text(name).into());
                                    self.bindings.insert(self.text(local).into(), spec.clone());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.import(n, &spec, names, ImportKind::Module);
            }
            "export_statement" => self.web_export(n),
            "assignment_expression" => {
                let left = n.child_by_field_name("left").map(|l| self.text(l)).unwrap_or("");
                if left.starts_with("module.exports") || left.starts_with("exports.") {
                    self.open_exports = true;
                }
            }
            "call_expression" => {
                let (Some(f), Some(args)) = (n.child_by_field_name("function"), n.child_by_field_name("arguments")) else {
                    return;
                };
                let arg = args.named_child(0);
                match f.kind() {
                    "import" => {
                        if let Some(s) = arg.and_then(|a| self.literal(a)) {
                            self.import(n, &s, vec![], ImportKind::Module);
                        }
                    }
                    "identifier" => match self.text(f) {
                        "require" => {
                            if let Some(s) = arg.and_then(|a| self.literal(a)) {
                                self.import(n, &s, vec![], ImportKind::Module);
                            }
                        }
                        "postMessage" => self.posts = true,
                        m @ ("emit" | "dispatch" | "listen" | "addEventListener") => self.event_call(m, None, args),
                        "dispatchEvent" => self.dispatch_event(arg),
                        _ => {}
                    },
                    "member_expression" => {
                        let Some(prop) = f.child_by_field_name("property") else { return };
                        match self.text(prop) {
                            "postMessage" => self.posts = true,
                            "dispatchEvent" => self.dispatch_event(arg),
                            "glob" if self.text(f) == "import.meta.glob" => {
                                if let Some(s) = arg.and_then(|a| self.literal(a)) {
                                    self.import(n, &s, vec![], ImportKind::Soft);
                                }
                            }
                            m => self.event_call(m, f.child_by_field_name("object"), args),
                        }
                    }
                    _ => {}
                }
            }
            "new_expression" => {
                let ctor = n.child_by_field_name("constructor").map(|c| self.text(c)).unwrap_or("");
                let arg = n.child_by_field_name("arguments").and_then(|a| a.named_child(0));
                let Some(arg) = arg else { return };
                if ctor == "URL"
                    && self.text(n).contains("import.meta.url")
                    && let Some(s) = self.literal(arg)
                {
                    let outer = n.parent().and_then(|p| p.parent());
                    let worker =
                        outer.and_then(|o| o.child_by_field_name("constructor")).is_some_and(|c| self.text(c).ends_with("Worker"));
                    self.import(n, &s, vec![], if worker { ImportKind::Worker } else { ImportKind::Soft });
                }
            }
            _ => {}
        }
    }

    fn dispatch_event(&mut self, arg: Option<Node>) {
        let Some(arg) = arg.filter(|a| a.kind() == "new_expression") else { return };
        let name = arg
            .child_by_field_name("arguments")
            .and_then(|a| a.named_child(0))
            .and_then(|a| self.literal(a));
        // `new Event('input')` pokes a DOM control; it isn't a message between our own files.
        const DOM: &[&str] = &[
            "blur", "change", "click", "focus", "input", "keydown", "keyup", "load", "mousedown", "mousemove", "mouseup", "pointerdown",
            "pointermove", "pointerup", "popstate", "resize", "scroll", "submit", "touchend", "touchmove", "touchstart", "wheel",
        ];
        self.emits.extend(name.filter(|n| !DOM.contains(&n.as_str())));
    }

    fn web_export(&mut self, n: Node) {
        let source = n.child_by_field_name("source").and_then(|s| self.literal(s));
        let mut names = vec![];
        let mut c = n.walk();
        let mut star = false;
        for child in n.children(&mut c) {
            match child.kind() {
                "*" => star = true,
                "default" => self.exports.push("default".into()),
                "namespace_export" => {
                    if let Some(id) = child.named_child(0) {
                        self.exports.push(self.text(id).into());
                    }
                }
                "export_clause" => {
                    let mut c = child.walk();
                    for s in child.named_children(&mut c) {
                        let Some(name) = s.child_by_field_name("name") else { continue };
                        let out = s.child_by_field_name("alias").unwrap_or(name);
                        names.push(self.text(name).to_string());
                        self.exports.push(self.text(out).trim_matches(['"', '\'']).into());
                    }
                }
                _ => {}
            }
        }
        if let Some(d) = n.child_by_field_name("declaration") {
            self.declared(d);
        }
        self.open_exports |= star;
        if let Some(s) = source {
            self.import(n, &s, names, ImportKind::Module);
        }
    }

    fn declared(&mut self, d: Node) {
        if let Some(name) = d.child_by_field_name("name") {
            self.exports.push(self.text(name).into());
            return;
        }
        let mut c = d.walk();
        let mut any = false;
        for v in d.named_children(&mut c) {
            match v.child_by_field_name("name") {
                Some(name) if name.kind() == "identifier" => {
                    self.exports.push(self.text(name).into());
                    any = true;
                }
                _ => self.open_exports = true,
            }
        }
        self.open_exports |= !any;
    }

    /// The template half of a component: `$store` reads and `on:event` handlers.
    fn svelte_template(&mut self, blocks: &[Range]) {
        let mut at = 0;
        let mut rest = String::new();
        for b in blocks {
            rest.push_str(&self.src[at..b.start_byte]);
            at = b.end_byte;
        }
        rest.push_str(&self.src[at..]);
        for chunk in rest.split(" on:").skip(1) {
            let name: String = chunk.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
            if !name.is_empty() {
                self.listens.push(Listen { name, from: None, store: false });
            }
        }
        let names: Vec<String> = self.bindings.keys().cloned().collect();
        for name in names {
            let needle = format!("${name}");
            let used = self.src.match_indices(&needle).any(|(i, _)| {
                !self.src[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    && !self.src[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
            });
            if used {
                self.stores.insert(name);
            }
        }
    }

    /// Returns whether to walk the children.
    fn rust(&mut self, n: Node, depth: usize) -> bool {
        let top = depth == 0 && n.parent().is_some_and(|p| p.kind() == "source_file");
        match n.kind() {
            "mod_item" if n.child_by_field_name("body").is_none() => {
                let Some(name) = n.child_by_field_name("name") else { return false };
                let name = self.text(name).to_string();
                // `#[path = ".."]` and `#[cfg(..)]` both make a missing `name.rs` legitimate.
                let mut prev = n.prev_named_sibling();
                let (mut path, mut soft) = (None, depth > 0);
                while let Some(p) = prev.filter(|p| p.kind() == "attribute_item") {
                    let t = self.text(p);
                    if t.starts_with("#[path") {
                        path = t.split('"').nth(1).map(str::to_string);
                    }
                    soft |= t.starts_with("#[cfg");
                    prev = p.prev_named_sibling();
                }
                let kind = if soft { ImportKind::Soft } else { ImportKind::Mod };
                self.import(n, &name, path.into_iter().collect(), kind);
                return false;
            }
            "use_declaration" => {
                if let Some(arg) = n.child_by_field_name("argument") {
                    let mut out = vec![];
                    self.use_tree(arg, "", &mut out);
                    for p in out {
                        self.rust_path(&p, depth);
                    }
                }
                return false;
            }
            "scoped_identifier" | "scoped_type_identifier" => {
                let t = self.text(n);
                self.rust_path(t, depth);
                return t.contains('<');
            }
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "const_item" | "static_item" | "type_item"
                if top =>
            {
                let mut c = n.walk();
                let public = n.children(&mut c).any(|c| c.kind() == "visibility_modifier");
                if let Some(name) = n.child_by_field_name("name").filter(|_| public) {
                    self.exports.push(self.text(name).into());
                }
            }
            "macro_invocation" => {
                // `include_str!("x.wgsl")` is how Rust uses a shader.
                let t = self.text(n);
                if t.starts_with("include")
                    && let Some(s) = t.split('"').nth(1)
                {
                    self.import(n, s, vec![], ImportKind::Asset);
                }
            }
            "call_expression" => {
                if let (Some(f), Some(args)) = (n.child_by_field_name("function"), n.child_by_field_name("arguments"))
                    && f.kind() == "field_expression"
                    && let Some(field) = f.child_by_field_name("field")
                {
                    self.event_call(self.text(field), None, args);
                }
            }
            _ => {}
        }
        true
    }

    fn use_tree(&self, n: Node, prefix: &str, out: &mut Vec<String>) {
        let join = |s: &str| if prefix.is_empty() { s.to_string() } else { format!("{prefix}::{s}") };
        match n.kind() {
            "use_list" => {
                let mut c = n.walk();
                for child in n.named_children(&mut c) {
                    self.use_tree(child, prefix, out);
                }
            }
            "scoped_use_list" => {
                let p = n.child_by_field_name("path").map(|p| join(self.text(p))).unwrap_or(prefix.to_string());
                if let Some(l) = n.child_by_field_name("list") {
                    self.use_tree(l, &p, out);
                }
            }
            "use_as_clause" => {
                if let Some(p) = n.child_by_field_name("path") {
                    self.use_tree(p, prefix, out);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => out.push(join(self.text(n).trim_end_matches("::*"))),
        }
    }

    fn rust_path(&mut self, p: &str, depth: usize) {
        let mut segs: Vec<&str> = p.split("::").map(|s| s.split('<').next().unwrap_or("").trim()).collect();
        // Inside `mod tests { .. }`, `super` is this file.
        let mut up = depth;
        while up > 0 && segs.first() == Some(&"super") {
            segs.remove(0);
            up -= 1;
        }
        if up < depth && segs.first() != Some(&"super") {
            segs.insert(0, "self");
        }
        if segs.len() > 1 || matches!(segs.first(), Some(&"crate")) {
            self.rust_paths.insert(segs.join("::"));
        }
    }

    fn python(&mut self, n: Node) {
        match n.kind() {
            "import_statement" => {
                let mut c = n.walk();
                let mods: Vec<String> = n
                    .named_children(&mut c)
                    .map(|m| self.text(m.child_by_field_name("name").unwrap_or(m)).to_string())
                    .collect();
                for m in mods {
                    self.import(n, &m, vec![], ImportKind::Path);
                }
            }
            "import_from_statement" => {
                let Some(m) = n.child_by_field_name("module_name") else { return };
                let mut c = n.walk();
                let names = n
                    .children_by_field_name("name", &mut c)
                    .map(|x| self.text(x.child_by_field_name("name").unwrap_or(x)).to_string())
                    .collect();
                self.import(n, self.text(m), names, ImportKind::Path);
            }
            "function_definition" | "class_definition" => {
                let parent = n.parent().map(|p| p.kind()).unwrap_or("");
                let outer = n.parent().and_then(|p| p.parent()).map(|p| p.kind()).unwrap_or("");
                if (parent == "module" || (parent == "decorated_definition" && outer == "module"))
                    && let Some(name) = n.child_by_field_name("name").map(|x| self.text(x))
                    && !name.starts_with('_')
                {
                    self.exports.push(name.into());
                }
            }
            "call" => {
                if let (Some(f), Some(args)) = (n.child_by_field_name("function"), n.child_by_field_name("arguments"))
                    && f.kind() == "attribute"
                    && let Some(a) = f.child_by_field_name("attribute")
                {
                    self.event_call(self.text(a), f.child_by_field_name("object"), args);
                }
            }
            _ => {}
        }
    }

    /// Shaders are often fragments stitched together in JS, so there is no grammar check here,
    /// only entry points, includes and bracket balance.
    fn shader(&mut self) {
        let mut open: Vec<(char, usize)> = vec![];
        let lines = highlight(Lang::Shader, self.src);
        for (i, l) in lines.iter().enumerate() {
            let t = l.text.trim_start();
            if t.starts_with("#include") || t.starts_with("#import") {
                if let Some(s) = t.split(['"', '<', '>']).nth(1) {
                    self.imports.push(Import { spec: s.into(), names: vec![], kind: ImportKind::Soft, line: i + 1 });
                }
                continue;
            }
            if let Some((_, after)) = t.split_once("fn ")
                && !t.starts_with("//")
            {
                let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !name.is_empty() {
                    self.exports.push(name);
                }
            }
            for &(a, b, tok) in &l.spans {
                if matches!(tok, Tok::Comment | Tok::Str) {
                    continue;
                }
                for c in l.text[a..b].chars() {
                    match c {
                        '(' | '[' | '{' => open.push((c, i + 1)),
                        ')' | ']' | '}' => {
                            let want = match c {
                                ')' => '(',
                                ']' => '[',
                                _ => '{',
                            };
                            match open.pop() {
                                Some((o, _)) if o == want => {}
                                _ => {
                                    self.problems.push(Problem { line: i + 1, msg: format!("unmatched `{c}`") });
                                    return;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some((c, line)) = open.pop() {
            self.problems.push(Problem { line, msg: format!("`{c}` is never closed") });
        }
    }

    fn finish(&mut self) {
        for l in &mut self.listens {
            l.from = l.from.take().and_then(|r| self.bindings.get(&r).cloned());
        }
        for s in &self.stores {
            if let Some(spec) = self.bindings.get(s) {
                self.listens.push(Listen { name: s.clone(), from: Some(spec.clone()), store: true });
            }
        }
        for p in std::mem::take(&mut self.rust_paths) {
            self.imports.push(Import { spec: p, names: vec![], kind: ImportKind::Path, line: 0 });
        }
        let mut seen = BTreeSet::new();
        self.exports.retain(|e| seen.insert(e.clone()));
    }
}

/// The contents of each `<script>` in a component.
fn script_blocks(src: &str) -> Vec<Range> {
    let point = |b: usize| {
        let row = src[..b].matches('\n').count();
        let column = b - src[..b].rfind('\n').map_or(0, |i| i + 1);
        tree_sitter::Point { row, column }
    };
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = src[at..].find("<script") {
        let Some(open) = src[at + i..].find('>') else { break };
        let start = at + i + open + 1;
        let Some(len) = src[start..].find("</script>") else { break };
        let end = start + len;
        out.push(Range { start_byte: start, end_byte: end, start_point: point(start), end_point: point(end) });
        at = end;
    }
    out
}

const KEYWORDS: &[&str] = &[
    "abstract", "and", "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "crate", "def",
    "default", "del", "do", "dyn", "elif", "else", "enum", "except", "export", "extends", "extern", "finally", "fn",
    "for", "from", "function", "global", "if", "impl", "implements", "import", "in", "instanceof", "interface", "is",
    "lambda", "let", "loop", "match", "mod", "move", "mut", "new", "not", "of", "or", "override", "pass", "pub",
    "raise", "ref", "return", "static", "struct", "super", "switch", "throw", "trait", "try", "type", "typeof",
    "unsafe", "use", "var", "void", "where", "while", "with", "yield",
];

/// Four greys don't need a grammar: a small lexer covers every language.
pub fn highlight(lang: Lang, src: &str) -> Vec<Line> {
    #[derive(Clone, Copy, PartialEq)]
    enum St {
        Code,
        Block,
        Html,
        Long(&'static str),
    }
    let hash = lang == Lang::Python;
    let mut st = St::Code;
    let mut out = vec![];
    for raw in src.lines() {
        let text = raw.replace('\t', "    ");
        let b = text.as_bytes();
        let mut spans: Vec<(usize, usize, Tok)> = vec![];
        let mut push = |a: usize, z: usize, t: Tok| match spans.last_mut() {
            Some(l) if l.2 == t => l.1 = z,
            _ if z > a => spans.push((a, z, t)),
            _ => {}
        };
        let mut i = 0;
        while i < b.len() {
            let rest = &text[i..];
            let until = |end: &str, skip: usize| rest[skip..].find(end).map(|p| i + skip + p + end.len());
            match st {
                St::Block | St::Html | St::Long(_) => {
                    let (end, tok) = match st {
                        St::Block => ("*/", Tok::Comment),
                        St::Html => ("-->", Tok::Comment),
                        St::Long(q) => (q, Tok::Str),
                        St::Code => unreachable!(),
                    };
                    let z = until(end, 0);
                    push(i, z.unwrap_or(b.len()), tok);
                    if z.is_some() {
                        st = St::Code;
                    }
                    i = z.unwrap_or(b.len());
                }
                St::Code => {
                    let c = rest.chars().next().unwrap_or(' ');
                    if (hash && c == '#') || (!hash && rest.starts_with("//")) {
                        push(i, b.len(), Tok::Comment);
                        break;
                    }
                    if !hash && rest.starts_with("/*") {
                        st = St::Block;
                        continue;
                    }
                    if lang == Lang::Svelte && rest.starts_with("<!--") {
                        st = St::Html;
                        continue;
                    }
                    let triple = ["\"\"\"", "'''"].into_iter().find(|q| hash && rest.starts_with(q));
                    if let Some(q) = triple {
                        push(i, i + 3, Tok::Str);
                        st = St::Long(q);
                        i += 3;
                    } else if c == '`' && lang.is_web() {
                        push(i, i + 1, Tok::Str);
                        st = St::Long("`");
                        i += 1;
                    } else if c == '"' || (c == '\'' && !matches!(lang, Lang::Rust | Lang::Shader)) {
                        let mut z = i + 1;
                        while z < b.len() && b[z] != c as u8 {
                            z += if b[z] == b'\\' { 2 } else { 1 };
                        }
                        // An escape may have jumped into the middle of a wide character.
                        z = (z + 1).min(b.len());
                        while !text.is_char_boundary(z) {
                            z += 1;
                        }
                        push(i, z, Tok::Str);
                        i = z;
                    } else if c.is_alphabetic() || c == '_' {
                        let len: usize =
                            rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').map(char::len_utf8).sum();
                        let key = KEYWORDS.binary_search(&&rest[..len]).is_ok();
                        push(i, i + len, if key { Tok::Key } else { Tok::Text });
                        i += len;
                    } else {
                        push(i, i + c.len_utf8(), Tok::Text);
                        i += c.len_utf8();
                    }
                }
            }
        }
        let indent = text.len() - text.trim_start().len();
        out.push(Line { indent, cols: text.trim_end().chars().count(), text, spans });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_sorted() {
        assert!(KEYWORDS.is_sorted());
    }

    #[test]
    fn web_facts() {
        let f = analyze(
            Lang::Js,
            "import A, { b as c } from './x.js';\nimport * as bus from './bus';\nexport const q = 1, r = 2;\n\
             export default class Foo {}\nexport { b2 as z } from './y';\nbus.on('open', () => {});\nc.emit('close');\n\
             el.dispatchEvent(new CustomEvent('hit')); el.dispatchEvent(new Event('input'));\nnew Worker(new URL('./w.js', import.meta.url));\n\
             const s = `é ${a}`; c.subscribe(x => 1);",
        );
        assert!(f.problems.is_empty(), "{:?}", f.problems);
        assert_eq!(f.exports, ["q", "r", "default", "Foo", "z"]);
        assert_eq!(f.emits.iter().cloned().collect::<Vec<_>>(), ["close", "hit"]);
        assert_eq!(f.imports[0].names, ["default", "b"]);
        assert!(f.imports.iter().any(|i| i.kind == ImportKind::Worker && i.spec == "./w.js"));
        assert_eq!((f.listens[0].name.as_str(), f.listens[0].from.as_deref()), ("open", Some("./bus")));
        assert!(f.listens.iter().any(|l| l.store && l.from.as_deref() == Some("./x.js")));
    }

    #[test]
    fn broken_code_is_reported_on_its_line() {
        assert_eq!(analyze(Lang::Js, "const a = 1;\nfunction f( {\n").problems.len(), 1);
        assert_eq!(analyze(Lang::Rust, "fn a() {}\nfn b( {}\n").problems[0].line, 2);
        assert_eq!(analyze(Lang::Shader, "fn a() {\n  // }\n").problems[0].line, 1);
        let s = analyze(Lang::Svelte, "<h1>{$count}</h1>\n<script lang=\"ts\">\nimport { count } from './s';\nlet = ;\n</script>");
        assert_eq!(s.problems[0].line, 4);
        assert!(s.listens.iter().any(|l| l.store && l.name == "count"));
    }

    #[test]
    fn rust_facts() {
        let f = analyze(
            Lang::Rust,
            "mod a;\nuse crate::{b::C, d};\npub fn go() { a::run(); super::up(); }\nmod tests { use super::*; use super::super::z; }",
        );
        let specs: Vec<_> = f.imports.iter().map(|i| i.spec.as_str()).collect();
        for s in ["a", "crate::b::C", "crate::d", "a::run", "super::up", "super::z"] {
            assert!(specs.contains(&s), "{s} not in {specs:?}");
        }
        assert_eq!(f.exports, ["go"]);
    }
}
