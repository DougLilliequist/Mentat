//! Looking things up, the way an IDE does: text in a file or in all of them,
//! files by a few letters of their name, and where a name is declared.

use crate::lang::Facts;
use crate::resolve::{Graph, Wire, file_name};
use crate::tree::within;
use std::collections::BTreeSet;

/// Byte range in a line, which counts from 0.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hit {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

pub struct Found {
    pub path: String,
    pub hit: Hit,
}

pub const MOST: usize = 500;

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Where `query` is in a line. Capitals in the query make case count.
fn in_line<'a>(text: &'a str, query: &'a str, whole: bool) -> impl Iterator<Item = (usize, usize)> + 'a {
    let (t, q) = (text.as_bytes(), query.as_bytes());
    let exact = whole || q.iter().any(|b| b.is_ascii_uppercase());
    let mut at = 0;
    std::iter::from_fn(move || {
        while !q.is_empty() && at + q.len() <= t.len() {
            let (a, b) = (at, at + q.len());
            let same = if exact { t[a..b] == *q } else { t[a..b].eq_ignore_ascii_case(q) };
            let alone = !whole || ((a == 0 || !is_word(t[a - 1])) && (b == t.len() || !is_word(t[b])));
            if same && alone && text.is_char_boundary(a) && text.is_char_boundary(b) {
                at = b;
                return Some((a, b));
            }
            at += 1;
        }
        None
    })
}

pub fn in_file(f: &Facts, query: &str, whole: bool) -> Vec<Hit> {
    let hits = |(line, l): (usize, &_)| in_line(text_of(l), query, whole).map(|(start, end)| Hit { line, start, end }).collect::<Vec<_>>();
    f.lines.iter().enumerate().flat_map(hits).collect()
}

fn text_of(l: &crate::lang::Line) -> &str {
    &l.text
}

/// One result a line, at most `MOST`.
pub fn in_files(g: &Graph, folder: &str, query: &str, whole: bool) -> Vec<Found> {
    let files = g.nodes.iter().filter(|n| within(folder, n.0));
    files
        .flat_map(|(path, n)| {
            n.facts.lines.iter().enumerate().filter_map(move |(line, l)| {
                let (start, end) = in_line(&l.text, query, whole).next()?;
                Some(Found { path: path.clone(), hit: Hit { line, start, end } })
            })
        })
        .take(MOST)
        .collect()
}

/// Files whose name has these letters in this order, best first: `hwg` finds `HelloWebGPU.js`.
pub fn files(g: &Graph, query: &str) -> Vec<String> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    let score = |text: &str| -> Option<i32> {
        let t: Vec<char> = text.chars().collect();
        // An extension only counts by itself when it's asked for: `hwg` isn't about .wgsl.
        let ext = if q.contains(&'.') { t.len() } else { t.iter().rposition(|c| *c == '.').unwrap_or(t.len()) };
        let start = |i: usize| i == 0 || !t[i - 1].is_alphanumeric() || (t[i].is_uppercase() && !t[i - 1].is_uppercase());
        let is = |i: usize, c: char| t[i].to_lowercase().next() == Some(c);
        let (mut total, mut at) = (0, 0);
        for (k, &c) in q.iter().enumerate() {
            // Letters in a row, or the next start of a word, or wherever it comes next.
            let next = match () {
                _ if k > 0 && at < t.len() && is(at, c) => at,
                _ => (at..t.len()).find(|&i| is(i, c) && start(i)).or_else(|| (at..t.len()).find(|&i| is(i, c)))?,
            };
            total += if k > 0 && next == at && next < ext { 6 } else if next < ext && start(next) { 5 } else { 0 };
            at = next + 1;
        }
        Some(total * 4 - t.len() as i32)
    };
    let mut list: Vec<(i32, &String)> = g
        .nodes
        .keys()
        .filter_map(|p| {
            let by_name = score(file_name(p)).map(|s| s + 1000);
            // With a slash, or when the name alone won't do, the whole path counts.
            by_name.or_else(|| score(p)).map(|s| (s, p))
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    list.into_iter().take(MOST).map(|l| l.1.clone()).collect()
}

/// The word around a character of a line, as a byte range.
pub fn word_at(text: &str, column: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let at = text.char_indices().nth(column).map(|c| c.0)?;
    if !is_word(b[at]) {
        return None;
    }
    let start = (0..at).rev().take_while(|&i| is_word(b[i])).last().unwrap_or(at);
    let end = (at..b.len()).take_while(|&i| is_word(b[i])).last().unwrap() + 1;
    Some((start, end))
}

const DECLARES: [&str; 21] = [
    "function", "class", "const", "let", "var", "fn", "struct", "enum", "trait", "type", "interface", "def", "mod", "static", "union", "override",
    "namespace", "alias", "macro_rules!", "#define", "uniform",
];

/// The name a line declares, if it does, and whether that's worth listing: locals aren't.
fn declared(l: &crate::lang::Line) -> Option<(usize, usize, bool)> {
    let text = &l.text;
    let mut last: Option<&str> = None;
    let mut at = 0;
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        // `var<uniform> name`, `function* name`, `pub(crate) fn name`
        let bare = word.split('<').next().unwrap().trim_end_matches('*');
        if let Some(k) = last {
            if k == "static" && (matches!(word, "async" | "get" | "set") || word.contains('(')) {
                break;
            }
            let skip = word.len() - word.trim_start_matches(['*', '&']).len();
            let name = word[skip..].bytes().take_while(|b| is_word(*b)).count();
            if matches!(word, "mut" | "ref" | "function" | "class" | "fn" | "enum") {
                at += part.len();
                last = Some(if word == "mut" || word == "ref" { k } else { bare });
                continue;
            }
            let local = matches!(k, "const" | "let" | "var" | "static") && l.indent > 0;
            return (name > 0).then_some((at + skip, at + skip + name, !local));
        }
        let known = DECLARES.iter().find(|d| **d == bare);
        if known.is_none() && !word.is_empty() && !bare.starts_with(['@', '#']) && !matches!(bare, "export" | "default" | "async" | "declare" | "abstract" | "unsafe" | "extern" | "readonly") && !bare.starts_with("pub") {
            break;
        }
        last = known.copied();
        at += part.len();
    }
    // A method: `name(..) {`, with maybe a word before it.
    let trimmed = text.trim_start();
    let lead = text.len() - trimmed.len();
    if lead == 0 || !trimmed.trim_end().ends_with('{') {
        return None;
    }
    let mut from = lead;
    for word in ["static ", "async ", "get ", "set ", "public ", "private ", "protected ", "*"] {
        from += if text[from..].starts_with(word) { word.len() } else { 0 };
    }
    let name = text[from..].bytes().take_while(|b| is_word(*b) || *b == b'#').count();
    let is = name > 0 && text[from + name..].starts_with('(') && !matches!(&text[from..from + name], "if" | "for" | "while" | "switch" | "catch" | "function" | "with" | "match");
    is.then_some((from, from + name, true))
}

/// What a file declares, in order.
pub fn symbols(f: &Facts) -> Vec<Hit> {
    let one = |(line, l): (usize, &crate::lang::Line)| declared(l).filter(|d| d.2).map(|(start, end, _)| Hit { line, start, end });
    f.lines.iter().enumerate().filter_map(one).collect()
}

fn declaration_in(f: &Facts, name: &str) -> Option<Hit> {
    f.lines.iter().enumerate().find_map(|(line, l)| declared(l).filter(|d| &l.text[d.0..d.1] == name).map(|(start, end, _)| Hit { line, start, end }))
}

/// Where the word at `hit` of `file` comes from: here, in what the file imports (through files that only pass
/// it on), or failing that in whichever file exports it.
pub fn declaration(g: &Graph, file: &str, hit: Hit) -> Option<Found> {
    let facts = &g.nodes.get(file)?.facts;
    let text = &facts.lines.get(hit.line)?.text;
    let name = &text[hit.start..hit.end];
    let found = |path: &str, hit: Hit| Found { path: path.into(), hit };
    if let Some(h) = declaration_in(facts, name) {
        return Some(found(file, h));
    }
    let mut seen = BTreeSet::new();
    let mut next = vec![file.to_string()];
    while let Some(at) = next.pop() {
        if !seen.insert(at.clone()) || seen.len() > 60 {
            continue;
        }
        let mut providers: Vec<(&String, bool)> =
            g.incoming(&at).filter(|e| e.0.2 == Wire::Import).map(|(k, e)| (&k.0, e.names.iter().any(|n| n == name))).collect();
        providers.sort_by_key(|p| !p.1);
        for (p, _) in &providers {
            if let Some(h) = g.nodes.get(*p).and_then(|n| declaration_in(&n.facts, name)) {
                return Some(found(p, h));
            }
        }
        next.extend(providers.into_iter().rev().filter(|p| p.1).map(|p| p.0.clone()));
    }
    // On an import's path: the file itself.
    let import = facts.imports.iter().find(|i| i.line == hit.line + 1 && i.spec.contains(name));
    if let Some(i) = import {
        let stem = |p: &str| file_name(p).split('.').next().unwrap_or("").to_string();
        let to = g.incoming(file).map(|e| &e.0.0).find(|p| stem(p) == stem(&i.spec));
        if let Some(p) = to {
            return Some(found(p, Hit { line: 0, start: 0, end: 0 }));
        }
    }
    g.nodes.iter().filter(|n| n.1.facts.exports.iter().any(|e| e == name)).find_map(|(p, n)| Some(found(p, declaration_in(&n.facts, name)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, analyze};

    fn names(lang: Lang, src: &str) -> Vec<String> {
        let f = analyze(lang, src);
        symbols(&f).iter().map(|h| f.lines[h.line].text[h.start..h.end].to_string()).collect()
    }

    #[test]
    fn text() {
        let f = analyze(Lang::Js, "const Cube = 1;\nlet cubes = Cube + cube;");
        assert_eq!(in_file(&f, "cube", false).len(), 4);
        assert_eq!(in_file(&f, "Cube", false).len(), 2, "capitals make case count");
        assert_eq!(in_file(&f, "cube", true), [Hit { line: 1, start: 19, end: 23 }]);
        assert_eq!(word_at("a.frameCount()", 4), Some((2, 12)));
        assert_eq!(word_at("a.b", 1), None);
        assert_eq!(in_file(&analyze(Lang::Js, "// å cube å"), "cube", false).len(), 1);
    }

    #[test]
    fn file_names() {
        let mut g = Graph::default();
        for p in ["src/hbao.wgsl", "src/ssrHiz.wgsl", "examples/HelloWebGPU.js", "src/core/BindGroupLayout.js", "src/index.js", "src/core/index.js"] {
            let facts = std::sync::Arc::new(analyze(Lang::Js, ""));
            g.nodes.insert(p.into(), crate::resolve::NodeInfo { facts, problems: vec![], loose: vec![] });
        }
        assert_eq!(files(&g, "hwg")[0], "examples/HelloWebGPU.js");
        assert_eq!(files(&g, "bgl")[0], "src/core/BindGroupLayout.js");
        assert_eq!(files(&g, "hbao.wg")[0], "src/hbao.wgsl");
        assert_eq!(files(&g, "core/index"), ["src/core/index.js"]);
        assert!(files(&g, "zzz").is_empty());
    }

    #[test]
    fn declarations() {
        let js = "import x from 'x';\nexport default class Mesh {\n  static async load(a) {\n    const local = 1;\n    if (a) {\n  }\n  draw() {\n}\nexport const size = 2;\nfunction* each() {}\nnew Mesh(size);";
        assert_eq!(names(Lang::Js, js), ["Mesh", "load", "draw", "size", "each"]);
        assert_eq!(names(Lang::Shader, "struct Out {\n@group(0) @binding(1) var<uniform> cam: Cam;\n@vertex fn vs() {"), ["Out", "cam", "vs"]);
        assert_eq!(names(Lang::Rust, "pub(crate) fn go() {}\npub struct A;\n    let mut x = 1;"), ["go", "A"]);
    }
}
