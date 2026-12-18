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
    Go,
    C,
    Cpp,
    Cuda,
    CSharp,
    Java,
    Asm,
    Php,
    Ruby,
    Kotlin,
    Swift,
    Scala,
    GdScript,
    GdScene,
    Verse,
    Css,
    /// `.scss`; `.sass`, its older form without braces, is `Sass`.
    Scss,
    Sass,
    Less,
    /// Not a file: an outside service on the API level, its lines the ways the project calls it.
    Service,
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
            "go" => Lang::Go,
            // A header is C until it reads as C++ (see `analyze`).
            "c" | "h" => Lang::C,
            "cc" | "cpp" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "ipp" | "tpp" => Lang::Cpp,
            "cu" | "cuh" => Lang::Cuda,
            "cs" => Lang::CSharp,
            "java" => Lang::Java,
            "s" | "S" | "asm" | "nasm" => Lang::Asm,
            "php" => Lang::Php,
            "rb" | "rake" => Lang::Ruby,
            "kt" | "kts" => Lang::Kotlin,
            "swift" => Lang::Swift,
            "scala" | "sc" => Lang::Scala,
            "gd" => Lang::GdScript,
            "tscn" | "tres" => Lang::GdScene,
            "verse" => Lang::Verse,
            "css" | "pcss" | "postcss" => Lang::Css,
            "scss" => Lang::Scss,
            "sass" => Lang::Sass,
            "less" => Lang::Less,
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
            Lang::Go => "Go",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::Cuda => "CUDA",
            Lang::CSharp => "C#",
            Lang::Java => "Java",
            Lang::Asm => "Assembly",
            Lang::Php => "PHP",
            Lang::Ruby => "Ruby",
            Lang::Kotlin => "Kotlin",
            Lang::Swift => "Swift",
            Lang::Scala => "Scala",
            Lang::GdScript => "GDScript",
            Lang::GdScene => "Godot scene",
            Lang::Verse => "Verse",
            Lang::Css => "CSS",
            Lang::Scss => "SCSS",
            Lang::Sass => "Sass",
            Lang::Less => "Less",
            Lang::Service => "Service",
        }
    }

    /// Languages that serve or call web APIs: not shaders, C, assembly or game scripts.
    pub fn speaks_http(self) -> bool {
        !matches!(self, Lang::Shader | Lang::C | Lang::Cpp | Lang::Cuda | Lang::Asm | Lang::GdScript | Lang::GdScene | Lang::Verse | Lang::Service) && !self.is_style()
    }

    /// Style sheets: they import each other, and code imports them; nothing else ties them.
    pub fn is_style(self) -> bool {
        matches!(self, Lang::Css | Lang::Scss | Lang::Sass | Lang::Less)
    }

    /// A syntax error the parser finds is one the compiler finds too. Not so for C and C++, whose macros a parser
    /// without the preprocessor misreads; CUDA's `<<<..>>>` too. Nor for Swift and Kotlin, whose grammars lag the
    /// languages (valid KotlinPoet read as broken).
    fn parse_errors_are_real(self) -> bool {
        !matches!(self, Lang::C | Lang::Cpp | Lang::Cuda | Lang::Swift | Lang::Kotlin)
    }

    /// Ties files together by the names of types, not by paths: what `compiled::types` reads.
    pub fn by_types(self) -> bool {
        matches!(self, Lang::CSharp | Lang::Java | Lang::Php | Lang::Ruby | Lang::Kotlin | Lang::Swift | Lang::Scala | Lang::GdScript | Lang::Verse)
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
    /// C and C++ `#include "x.h"`: a path, found next to the file or through folders only the build knows.
    Include,
    /// `#include <x.h>`: the system's, unless the project has it.
    SystemInclude,
    /// A Go import path; `names` has its alias, when it has one.
    Package,
    /// A C# `using` or a Java `import`: a namespace or package, or one type in one (`a.b.C`). `names` has "global"
    /// for a C# `global using`, which counts in every file.
    Using,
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
    /// Its Go package, C# namespace or Java package.
    pub space: String,
    /// Names it uses, for the languages where a name and not a path ties files together (Go and the typed ones). Go's
    /// `pkg.Name` is one entry.
    pub uses: BTreeSet<String>,
    /// The HTTP routes it serves: by its code, and by its place for the frameworks that route by file (`analyze_at`).
    pub routes: Vec<crate::http::Route>,
    /// The HTTP requests it sends.
    pub requests: Vec<crate::http::Request>,
    /// The outside services it calls, by name, with how: the library it imports, or the requests it sends.
    pub services: BTreeMap<String, Vec<String>>,
}

impl Facts {
    /// It sends events: emits one by name, or posts to a worker.
    pub fn emits_any(&self) -> bool {
        !self.emits.is_empty() || self.posts
    }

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
            space: String::new(),
            uses: BTreeSet::new(),
            routes: vec![],
            requests: vec![],
            services: BTreeMap::new(),
        }
    }

    /// It serves routes, sends requests or uses a service.
    pub fn speaks(&self) -> bool {
        !self.routes.is_empty() || !self.requests.is_empty() || !self.services.is_empty()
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

/// A file's facts, with the routes its place serves (Next.js, SvelteKit, Nuxt).
impl Line {
    /// Text that is not code: one span, as it is.
    pub fn plain(text: &str) -> Line {
        Line { text: text.into(), spans: vec![(0, text.len(), Tok::Text)], indent: 0, cols: text.trim_end().chars().count() }
    }

    /// The code of the line, without comments and strings, its pieces apart.
    pub fn code(&self) -> String {
        self.spans.iter().filter(|s| matches!(s.2, Tok::Text | Tok::Key)).map(|s| &self.text[s.0..s.1]).collect::<Vec<_>>().join(" ")
    }
}

pub fn analyze_at(lang: Lang, src: &str, path: &str) -> Facts {
    let mut f = analyze(lang, src);
    if lang.speaks_http() {
        for r in crate::http::file_routes(path, &f.exports) {
            if !f.routes.contains(&r) {
                f.routes.push(r);
            }
        }
    }
    f
}

pub fn analyze(lang: Lang, src: &str) -> Facts {
    // One pass of the highlighter serves the code view, the C++ test and Verse (C and C++ highlight alike).
    let lines = highlight(lang, src);
    let mut w = Walk {
        src,
        lines: &lines,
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
        space: String::new(),
        uses: BTreeSet::new(),
    };
    let lang = match lang {
        Lang::C if reads_as_cpp(&lines) => Lang::Cpp,
        l => l,
    };
    w.lang = lang;
    match lang {
        Lang::Shader => w.shader(),
        Lang::Asm => w.asm(),
        Lang::GdScene => w.scene(),
        Lang::Verse => w.verse(),
        Lang::Css | Lang::Scss | Lang::Sass | Lang::Less => w.style(),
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
    let Walk { exports, open_exports, imports, emits, listens, posts, problems, funcs, space, uses, .. } = w;
    let (routes, requests, services) = if lang.speaks_http() {
        let (routes, requests) = crate::http::scan(lang, &lines);
        let services = crate::http::services(&imports, &requests);
        (routes, requests, services)
    } else {
        Default::default()
    };
    Facts { lang, lines, exports, open_exports, imports, emits, listens, posts, problems, funcs, start: 0, space, uses, routes, requests, services }
}

struct Walk<'a> {
    src: &'a str,
    /// `src`, highlighted.
    lines: &'a [Line],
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
    space: String,
    uses: BTreeSet<String>,
}

const EMIT: &[&str] = &["emit", "trigger", "publish", "fire", "dispatch"];
const LISTEN: &[&str] = &["on", "once", "addListener", "addEventListener", "subscribe", "listen"];

impl<'a> Walk<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    /// A name the file uses; most come many times, so only the first is copied.
    fn uses_name(&mut self, n: Node) {
        let t = self.text(n);
        // `_` is a place for nothing, not a name (Go, Scala).
        if t != "_" && !self.uses.contains(t) {
            self.uses.insert(t.into());
        }
    }

    fn parse(&mut self, ranges: &[Range]) {
        let mut p = Parser::new();
        let language = match self.lang {
            Lang::Js => tree_sitter_javascript::LANGUAGE,
            Lang::Ts | Lang::Svelte => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
            Lang::Rust => tree_sitter_rust::LANGUAGE,
            Lang::Python => tree_sitter_python::LANGUAGE,
            Lang::Go => tree_sitter_go::LANGUAGE,
            Lang::C => tree_sitter_c::LANGUAGE,
            Lang::Cpp | Lang::Cuda => tree_sitter_cpp::LANGUAGE,
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE,
            Lang::Java => tree_sitter_java::LANGUAGE,
            Lang::Php => tree_sitter_php::LANGUAGE_PHP,
            Lang::Ruby => tree_sitter_ruby::LANGUAGE,
            Lang::Kotlin => tree_sitter_kotlin_ng::LANGUAGE,
            Lang::Swift => tree_sitter_swift::LANGUAGE,
            Lang::Scala => tree_sitter_scala::LANGUAGE,
            Lang::GdScript => tree_sitter_gdscript::LANGUAGE,
            Lang::Shader | Lang::Asm | Lang::GdScene | Lang::Verse | Lang::Css | Lang::Scss | Lang::Sass | Lang::Less | Lang::Service => return,
        };
        if p.set_language(&language.into()).is_err() || p.set_included_ranges(ranges).is_err() {
            return;
        }
        let Some(tree) = p.parse(self.src, None) else { return };
        let root = tree.root_node();
        if root.has_error() && self.lang.parse_errors_are_real() {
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
            Lang::Go => self.go(n),
            Lang::C | Lang::Cpp | Lang::Cuda => self.include(n),
            Lang::GdScript => self.gdscript(n),
            l if l.by_types() => self.typed(n),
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

    /// Go: imports, the package, what the file declares outside its functions, and the names it uses.
    fn go(&mut self, n: Node) {
        match n.kind() {
            "package_clause" => {
                if let Some(id) = n.named_child(0) {
                    self.space = self.text(id).into();
                }
            }
            "import_spec" => {
                let Some(path) = n.child_by_field_name("path") else { return };
                let spec = self.text(path).trim_matches(['"', '`']).to_string();
                let alias = n.child_by_field_name("name").map(|a| self.text(a).to_string());
                self.import(n, &spec, alias.into_iter().collect(), ImportKind::Package);
            }
            "function_declaration" | "type_spec" | "type_alias" | "const_spec" | "var_spec" if outside_functions(n) => {
                let mut c = n.walk();
                let names: Vec<String> = n.children_by_field_name("name", &mut c).map(|x| self.text(x).to_string()).filter(|x| x != "_").collect();
                self.exports.extend(names);
            }
            "identifier" | "type_identifier" => {
                self.uses_name(n);
            }
            "selector_expression" => {
                if let (Some(o), Some(f)) = (n.child_by_field_name("operand"), n.child_by_field_name("field"))
                    && o.kind() == "identifier"
                {
                    self.uses.insert(format!("{}.{}", self.text(o), self.text(f)));
                }
            }
            "qualified_type" => {
                if let (Some(p), Some(t)) = (n.child_by_field_name("package"), n.child_by_field_name("name")) {
                    self.uses.insert(format!("{}.{}", self.text(p), self.text(t)));
                }
            }
            _ => {}
        }
    }

    /// C and C++: what it includes. The rest is the build's business.
    fn include(&mut self, n: Node) {
        if n.kind() == "preproc_include"
            && let Some(p) = n.child_by_field_name("path")
        {
            let kind = if p.kind() == "system_lib_string" { ImportKind::SystemInclude } else { ImportKind::Include };
            let spec = self.text(p).trim_matches(['"', '<', '>']).to_string();
            if !spec.is_empty() {
                self.import(n, &spec, vec![], kind);
            }
        }
    }

    /// The typed languages (C#, Java, Kotlin, Scala, Swift, PHP, Ruby): the namespace or package, what it imports,
    /// the types it declares, and the names it uses. PHP's and Ruby's file paths too.
    fn typed(&mut self, n: Node) {
        let kind = n.kind();
        match kind {
            "package_declaration" | "package_header" | "package_clause" | "namespace_definition" | "namespace_declaration"
            | "file_scoped_namespace_declaration"
                if self.space.is_empty() =>
            {
                let name = n.child_by_field_name("name").map_or_else(|| self.text(n), |x| self.text(x));
                self.space = dotted(name.split_whitespace().filter(|w| !matches!(*w, "package" | "namespace")).collect::<String>().trim_end_matches(';'));
            }
            "using_directive" | "import_declaration" | "import" | "namespace_use_declaration" => {
                let t = self.text(n);
                let global = t.trim_start().starts_with("global ");
                for mut spec in import_specs(t) {
                    // `import static a.b.C.member;` is about the type C.
                    if self.lang == Lang::Java && t.contains(" static ") && !spec.ends_with(".*") {
                        spec = spec.rsplit_once('.').map_or(spec.clone(), |(a, _)| a.to_string());
                    }
                    self.import(n, &spec, if global { vec!["global".into()] } else { vec![] }, ImportKind::Using);
                }
            }
            "class_declaration" | "struct_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration"
            | "record_struct_declaration" | "delegate_declaration" | "annotation_type_declaration" | "object_declaration"
            | "type_alias" | "class_definition" | "object_definition" | "trait_definition" | "enum_definition"
            | "protocol_declaration" | "typealias_declaration" | "trait_declaration" | "class" | "module" => {
                // A Swift extension adds to a type declared elsewhere: it uses that type.
                if n.child_by_field_name("declaration_kind").is_some_and(|k| self.text(k) == "extension") {
                    return;
                }
                let name = n.child_by_field_name("name").or_else(|| n.child_by_field_name("type")).or_else(|| {
                    let mut c = n.walk();
                    n.named_children(&mut c).find(|c| matches!(c.kind(), "identifier" | "type_identifier" | "constant" | "name"))
                });
                if let Some(name) = name {
                    // `Outer::Inner`, `Box<T>`: the name itself.
                    let t = self.text(name);
                    let t = t.rsplit("::").next().unwrap_or(t).split(['<', '(', ' ']).next().unwrap_or("");
                    if !t.is_empty() {
                        self.exports.push(t.into());
                    }
                }
            }
            // Kotlin's functions outside a class are imported by name too.
            "function_declaration" if self.lang == Lang::Kotlin && n.parent().is_some_and(|p| p.kind() == "source_file") => {
                if let Some(name) = n.child_by_field_name("name") {
                    self.exports.push(self.text(name).into());
                }
            }
            "identifier" | "type_identifier" | "simple_identifier" | "constant" | "name" => {
                self.uses_name(n);
            }
            // PHP's `require __DIR__ . '/x.php'`: the path in it, from the file's folder.
            "include_expression" | "include_once_expression" | "require_expression" | "require_once_expression" => {
                if let Some(p) = self.last_string(n) {
                    self.import(n, p.trim_start_matches('/'), vec![], ImportKind::Include);
                }
            }
            // Ruby: `require_relative 'x'` from the file's folder; `require 'x'` from where the load path is, often `lib`.
            "call" if self.lang == Lang::Ruby => {
                let method = n.child_by_field_name("method").map(|m| self.text(m));
                let kind = match method {
                    Some("require_relative") => ImportKind::Include,
                    Some("require") => ImportKind::SystemInclude,
                    _ => return,
                };
                if let Some(p) = n.child_by_field_name("arguments").and_then(|a| self.last_string(a)) {
                    let p = if p.ends_with(".rb") { p } else { format!("{p}.rb") };
                    self.import(n, &p, vec![], kind);
                }
            }
            _ => {}
        }
    }

    /// The last plain string literal in `n`, without its quotes.
    fn last_string(&self, n: Node) -> Option<String> {
        let mut found = None;
        let mut stack = vec![n];
        while let Some(x) = stack.pop() {
            if matches!(x.kind(), "string" | "encapsed_string" | "string_literal") {
                let t = self.text(x).trim_matches(['"', '\'']);
                if !t.contains(['$', '#', '{']) && found.as_ref().is_none_or(|f: &(usize, String)| x.start_byte() > f.0) {
                    found = Some((x.start_byte(), t.to_string()));
                }
                continue;
            }
            let mut c = x.walk();
            stack.extend(x.named_children(&mut c));
        }
        found.map(|f| f.1)
    }

    /// Assembly: no grammar for all its dialects, so its includes line by line (GNU `.include`, NASM `%include`,
    /// MASM `include`, and the preprocessor's `#include` in `.S`), and the symbols it makes global.
    fn asm(&mut self) {
        for (i, raw) in self.src.lines().enumerate() {
            let t = raw.trim_start();
            let word = t.split_whitespace().next().unwrap_or("");
            let rest = t[word.len()..].trim();
            let is = |words: &[&str]| words.iter().any(|w| word.eq_ignore_ascii_case(w));
            if is(&[".include", "%include", "#include", "include"]) {
                let system = rest.starts_with('<');
                let spec: String = rest.trim_start_matches(['"', '<', '\'']).chars().take_while(|c| !matches!(c, '"' | '>' | '\'' | ';' | ' ' | '\t')).collect();
                if !spec.is_empty() {
                    let kind = if system { ImportKind::SystemInclude } else { ImportKind::Include };
                    self.imports.push(Import { spec, names: vec![], kind, line: i + 1 });
                }
            } else if is(&[".globl", ".global", "global", "public"]) {
                // The code of the line, comments gone as `highlight` sees them; `@` starts one on ARM too.
                let code = self.lines.get(i).map(Line::code).unwrap_or_default();
                let names = code.trim_start().strip_prefix(word).unwrap_or("").split('@').next().unwrap_or("");
                self.exports.extend(names.split([',', ' ', '\t', ':']).filter(|s| !s.is_empty()).map(String::from));
            }
        }
    }

    /// A style sheet: what it imports. `@import "a.css" screen;`, `@import url(a.css);`, Sass's `@import 'a', 'b';`,
    /// `@use "a" as b;` and `@forward "a";`, Less's `@import (reference) "a";`. Sass's own modules (`sass:math`), other
    /// sites and packages (`~pkg`) are no file here. No errors: without the build's load paths, a miss proves nothing.
    fn style(&mut self) {
        for (i, line) in self.lines.iter().enumerate() {
            let mut t = line.text.clone();
            for s in line.spans.iter().filter(|s| s.2 == Tok::Comment).rev() {
                t.replace_range(s.0..s.1, "");
            }
            let t = t.trim_start();
            let Some((word, rest)) = ["@import", "@use", "@forward"].iter().find_map(|w| t.strip_prefix(w).map(|r| (*w, r))) else { continue };
            if !rest.starts_with(char::is_whitespace) && !rest.starts_with(['"', '\'', '(']) && !rest.starts_with("url(") {
                continue;
            }
            let mut rest = rest.trim_start();
            // Less's options.
            if let Some(after) = rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
                rest = after.1.trim_start();
            }
            let pieces: Vec<&str> = if word == "@import" { rest.split(',').collect() } else { vec![rest] };
            for piece in pieces {
                let p = piece.trim_start();
                let p = p.strip_prefix("url(").unwrap_or(p).trim_start();
                let spec: String = p.trim_start_matches(['"', '\'']).chars().take_while(|c| !matches!(c, '"' | '\'' | ')' | ';' | ' ' | '\t')).collect();
                let outside = spec.starts_with("sass:") || spec.starts_with('~') || spec.contains("://") || spec.starts_with("//") || spec.contains("#{");
                if !spec.is_empty() && !outside {
                    self.imports.push(Import { spec, names: vec![], kind: ImportKind::Soft, line: i + 1 });
                }
            }
        }
    }

    /// GDScript: every `res://` path it names (`preload`, `load`, `extends "…"`), its `class_name`, which every script
    /// can use by name, and the names it uses.
    fn gdscript(&mut self, n: Node) {
        match n.kind() {
            "string" => {
                let t = self.text(n).trim_matches(['"', '\'']);
                if t.starts_with("res://") {
                    self.import(n, t, vec![], ImportKind::Include);
                }
            }
            "class_name_statement" => {
                if let Some(name) = n.child_by_field_name("name") {
                    self.exports.push(self.text(name).into());
                }
            }
            "identifier" | "name" | "type" => {
                self.uses_name(n);
            }
            _ => {}
        }
    }

    /// A Godot scene or resource: the scripts, scenes and resources it names as `path="res://…"`.
    fn scene(&mut self) {
        for (i, line) in self.src.lines().enumerate() {
            for part in line.split("path=\"").skip(1) {
                let spec: String = part.chars().take_while(|c| *c != '"').collect();
                if spec.starts_with("res://") {
                    self.imports.push(Import { spec, names: vec![], kind: ImportKind::Include, line: i + 1 });
                }
            }
        }
    }

    /// Verse, which has no published grammar: what it declares (`name := class(…)`, `struct`, `interface`, `enum`,
    /// `module`) and the names it uses, from its code, not its comments or strings.
    fn verse(&mut self) {
        for l in self.lines {
            let code = l.code();
            if let Some((head, tail)) = code.split_once(":=") {
                let name: String = head.trim().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let kind: String = tail.trim_start().chars().take_while(|c| c.is_alphabetic()).collect();
                if !name.is_empty() && matches!(kind.as_str(), "class" | "struct" | "interface" | "enum" | "module") {
                    self.exports.push(name);
                }
            }
            let words = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| w.starts_with(|c: char| c.is_alphabetic() || c == '_'));
            self.uses.extend(words.map(String::from));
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

/// A `.h` (or `.c`) with C++ in its code, not in its comments or strings: `::` before a name (`std::x`, not the
/// `::` of GCC's inline assembly), or a word only C++ has.
fn reads_as_cpp(lines: &[Line]) -> bool {
    lines.iter().filter(|l| ["::", "template", "namespace", "class"].iter().any(|w| l.text.contains(w))).any(|l| {
        // The code of the line, without comments and strings: `class` and `template` are fine names in C.
        let code = l.code();
        let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
        let after = |w: &str| code.find(w).map(|i| code[i + w.len()..].trim_start());
        let scope = code.match_indices("::").any(|(i, _)| code[i + 2..].starts_with(|c: char| c.is_alphabetic() || c == '_'));
        let template = words.first() == Some(&"template") && after("template").is_some_and(|r| r.starts_with('<'));
        // `namespace x {`, `class X {` or `class X : public Y`, at the start of the line.
        let opens = |kw: &str| words.first() == Some(&kw) && words.len() >= 2 && after(words[1]).is_some_and(|r| r.starts_with(['{', ':']) && !r.starts_with("::"));
        scope || template || opens("namespace") || opens("class")
    })
}

/// PHP's `A\B` is `A.B`, as the other languages write it.
fn dotted(s: &str) -> String {
    s.trim().trim_start_matches('\\').replace('\\', ".")
}

/// What one import statement names, each as `a.b.C` or `a.b.*`, in any of the typed languages:
/// `using X = A.B;`, `import a.b.{C, D => E}`, `use A\B\{C, D as E};`, `import a.b._`, `import a.b.C as D`.
fn import_specs(statement: &str) -> Vec<String> {
    let body: String = statement
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .filter(|w| !matches!(*w, "global" | "using" | "static" | "import" | "use" | "function" | "const" | "given"))
        .collect::<Vec<_>>()
        .join(" ");
    // C#'s alias, `using X = A.B;`: what follows the `=`. Not Scala's `=>`, which renames in braces.
    let alias = body.char_indices().find(|&(i, c)| c == '=' && !body[i + 1..].starts_with('>')).map(|(i, _)| i);
    let body = alias.map_or(body.as_str(), |i| &body[i + 1..]).trim();
    let mut out = vec![];
    // Commas inside braces are one group; outside, separate imports.
    let (mut depth, mut start, mut parts) = (0, 0, vec![]);
    for (i, c) in body.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    let one = |s: &str| -> String {
        let s = s.split(" as ").next().unwrap_or(s).split("=>").next().unwrap_or(s);
        let s = dotted(s).replace(' ', "");
        match s.strip_suffix("._") {
            Some(p) => format!("{p}.*"),
            None => s,
        }
    };
    for p in parts {
        match p.split_once('{') {
            Some((head, items)) => {
                let head = dotted(head).trim_end_matches('.').to_string();
                for item in items.trim_end_matches('}').split(',').map(str::trim).filter(|i| !i.is_empty()) {
                    let item = one(item);
                    out.push(if item == "_" || item == "*" { format!("{head}.*") } else { format!("{head}.{item}") });
                }
            }
            None => out.push(one(p)),
        }
    }
    out.retain(|s| !s.is_empty() && s != "*");
    out
}

/// Not inside a Go function: declared for the whole package.
fn outside_functions(n: Node) -> bool {
    let mut at = n.parent();
    while let Some(p) = at {
        if matches!(p.kind(), "function_declaration" | "method_declaration" | "func_literal") {
            return false;
        }
        at = p.parent();
    }
    true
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
    "abstract", "and", "as", "async", "auto", "await", "bool", "break", "byte", "case", "catch", "chan", "char",
    "class", "const", "continue", "crate", "def", "default", "defer", "del", "delete", "do", "double", "dyn", "elif",
    "else", "enum", "except", "explicit", "export", "extends", "extern", "final", "finally", "float", "fn", "for",
    "from", "func", "function", "global", "go", "goto", "if", "impl", "implements", "import", "in", "inline",
    "instanceof", "int", "interface", "internal", "is", "lambda", "let", "long", "loop", "match", "mod", "move", "mut",
    "namespace", "new", "not", "of", "operator", "or", "override", "package", "pass", "private", "protected", "pub",
    "public", "raise", "readonly", "ref", "return", "sealed", "select", "short", "signed", "sizeof", "static", "struct",
    "super", "switch", "template", "this", "throw", "throws", "trait", "try", "type", "typedef", "typename", "typeof",
    "union", "unsafe", "unsigned", "use", "using", "var", "virtual", "void", "volatile", "where", "while", "with",
    "yield",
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
    let hash = matches!(lang, Lang::Python | Lang::GdScript | Lang::Verse | Lang::Ruby);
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
                    let asm = lang == Lang::Asm && (c == ';' || (c == '#' && rest[1..].chars().next().is_none_or(char::is_whitespace)));
                    // PHP has `#` comments too, apart from its `#[Attribute]`.
                    let php = lang == Lang::Php && c == '#' && !rest.starts_with("#[");
                    // In plain CSS, `//` is part of a URL: `url(https://…)`.
                    if (hash && c == '#') || (!hash && lang != Lang::Css && rest.starts_with("//")) || asm || php {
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
                    } else if c == '`' && (lang.is_web() || lang == Lang::Go) {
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
    fn c_or_cpp() {
        let lang = |src: &str| analyze(Lang::C, src).lang;
        // Words C may use as names.
        assert_eq!(lang("char template[] = \"/tmp/XXXXXX\";\nint fd = mkstemp(template);\n"), Lang::C);
        assert_eq!(lang("struct class *class;\nint virtual = 1, operator = 2;\n"), Lang::C);
        assert_eq!(lang("// a C++ class: std::vector\nint x;\n"), Lang::C);
        // And C++ itself.
        for cpp in ["namespace db {\n}\n", "template <typename T>\nT max(T a);\n", "class Table : public Base {\n};\n", "std::string s;\n", "class Env {\n};\n"] {
            assert_eq!(lang(cpp), Lang::Cpp, "{cpp}");
        }
    }

    #[test]
    fn assembly() {
        let f = analyze(Lang::Asm, "global main ; called by crt0\n.globl a, b # two\n%include \"x.inc\"\nmov r0, #1\n");
        assert_eq!(f.exports, ["main", "a", "b"]);
        assert_eq!(f.imports.len(), 1);
        let comment = |line: &Line| line.spans.iter().filter(|s| s.2 == Tok::Comment).map(|s| &line.text[s.0..s.1]).collect::<String>();
        assert_eq!(comment(&f.lines[0]), "; called by crt0");
        assert_eq!(comment(&f.lines[1]), "# two");
        assert_eq!(comment(&f.lines[3]), "", "an ARM immediate is not a comment");
        let f = analyze(Lang::Asm, "#include \"mmu.h\"\n/* a\n block */\nmovl %eax, %ebx // x\n");
        assert_eq!(comment(&f.lines[0]), "");
        assert_eq!(comment(&f.lines[1]) + &comment(&f.lines[2]), "/* a block */");
        assert_eq!(comment(&f.lines[3]), "// x");
    }

    #[test]
    fn hash_comments() {
        let comments = |lang: Lang, src: &str| highlight(lang, src).iter().flat_map(|l| l.spans.iter().filter(|s| s.2 == Tok::Comment).map(|s| l.text[s.0..s.1].to_string()).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(comments(Lang::Ruby, "x = \"#{y}\" # why\n"), ["# why"]);
        assert_eq!(comments(Lang::Php, "<?php\n#[Route('/x')]\n$a = 1; # one\n// two\n"), ["# one", "// two"]);
    }

    #[test]
    fn go_blank() {
        let f = analyze(Lang::Go, "package p\n\nvar _ io.Reader = (*R)(nil)\n\nfunc F() { for _, x := range xs { use(x) } }\n");
        assert_eq!(f.exports, ["F"]);
        assert!(!f.uses.contains("_"));
    }

    #[test]
    fn import_statements() {
        assert_eq!(import_specs("using X = A.B.C;"), ["A.B.C"]);
        assert_eq!(import_specs("global using App.Models;"), ["App.Models"]);
        assert_eq!(import_specs("import a.b.{C, D => E, _}"), ["a.b.C", "a.b.D", "a.b.*"]);
        assert_eq!(import_specs("use App\\Http\\{Request, Response as R};"), ["App.Http.Request", "App.Http.Response"]);
        assert_eq!(import_specs("use App\\Models\\User, App\\Models\\Post;"), ["App.Models.User", "App.Models.Post"]);
        assert_eq!(import_specs("import a.b._"), ["a.b.*"]);
        assert_eq!(import_specs("import com.x.Thing as Other"), ["com.x.Thing"]);
        assert_eq!(import_specs("import java.util.*;"), ["java.util.*"]);
    }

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
