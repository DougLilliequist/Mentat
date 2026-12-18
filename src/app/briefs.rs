//! While an agent is at work, a file it changes shows what the change is about in place of its code: the note from
//! its plan before it is written, and what was changed after (`brief`). The agent's turn is over once nothing has
//! changed for `QUIET`; then all of them dither back into their code together, with the changed lines marked.

use super::*;
use crate::brief::{self, Brief};
use crate::lang::Facts;
use std::sync::Arc;

/// Nothing changed for this long: the turn is over. It covers an agent thinking between two files.
pub(super) const QUIET: f64 = 10.0;
/// The summary dithers into the code in this long.
const REVEAL: f64 = 0.6;
/// Changed lines stay marked this long after.
const MARKED: f64 = 60.0;
/// More files than this at once is a checkout or a pull, not somebody's work.
const AT_ONCE: usize = 12;
/// An agent that called the link this recently is still at work in the project.
pub(super) const LATELY: f64 = 120.0;

pub(super) struct Shown {
    /// The file as it was before this turn.
    base: Arc<Facts>,
    pub brief: Brief,
    /// What the agent said it would do, from its plan.
    pub note: String,
    /// When its turn ended.
    revealed: Option<f64>,
}

/// What a device shows of a change.
pub(super) enum Phase<'a> {
    /// The summary, in place of the code.
    Summary(&'a Shown),
    /// The summary going; this much of it is left.
    Revealing(f32),
    /// The code, with the lines this turn changed.
    Marked(&'a Shown),
}

#[derive(Default)]
pub(super) struct Briefs {
    list: BTreeMap<String, Shown>,
    /// The last time an agent did anything.
    stirred: f64,
}

impl Briefs {
    fn end(&self, s: &Shown) -> f64 {
        s.revealed.unwrap_or(self.stirred + QUIET)
    }

    pub fn phase(&self, path: &str, now: f64) -> Option<Phase<'_>> {
        let s = self.list.get(path)?;
        let t = now - self.end(s);
        Some(match t {
            _ if t < 0.0 => Phase::Summary(s),
            _ if t < REVEAL => Phase::Revealing(1.0 - (t / REVEAL) as f32),
            _ if t < MARKED => Phase::Marked(s),
            _ => return None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// An agent did something at `t` (wrote a file, called the link, says it is at work): its turn goes on.
    pub fn stir(&mut self, t: f64) {
        self.stirred = self.stirred.max(t);
    }

    /// Ends the turn that went quiet by `now`, and lets go of what is old. Once a frame: after what was heard
    /// meanwhile, before what changed now.
    pub fn settle(&mut self, now: f64) {
        let end = self.stirred + QUIET;
        if now >= end {
            for s in self.list.values_mut().filter(|s| s.revealed.is_none()) {
                s.revealed = Some(end);
            }
        }
        self.list.retain(|_, s| s.revealed.is_none_or(|t| now - t < MARKED));
    }

    /// Files changed: what each change is, against the file as it was before this turn. `said` is what the agent
    /// said of a file it wrote (its plan's note, maybe none), and `None` for one no agent wrote: a person's own save,
    /// or a pull, is no agent's thought, and shows as code.
    pub fn changed(&mut self, before: &Graph, after: &Graph, news: &[Change], said: impl Fn(&str) -> Option<String>) {
        // Files whose text changed: what turned red or mended through another file's change was not written.
        let written: Vec<(&String, &Arc<Facts>)> = news
            .iter()
            .filter_map(Change::written)
            .filter_map(|p| after.nodes.get(p).map(|n| (p, &n.facts)))
            .filter(|(p, new)| before.nodes.get(*p).is_none_or(|o| !Arc::ptr_eq(&o.facts, new)))
            .collect();
        if written.len() > AT_ONCE {
            return;
        }
        for (p, new) in written {
            let Some(note) = said(p) else { continue };
            let base = match self.list.get(p) {
                Some(s) if s.revealed.is_none() => s.base.clone(),
                _ => before.nodes.get(p).map_or_else(|| Arc::new(Facts::empty(new.lang)), |n| n.facts.clone()),
            };
            let note = if note.is_empty() { self.list.get(p).map(|s| s.note.clone()).unwrap_or_default() } else { note };
            match brief::of(&base, new) {
                Some(brief) => {
                    self.list.insert(p.clone(), Shown { base, brief, note, revealed: None });
                }
                None => {
                    self.list.remove(p);
                }
            }
        }
    }

    /// Asks for a frame when the next of them changes: the turn is over, or the bars go. True while one dithers away.
    pub fn tick(&self, ctx: &egui::Context, now: f64) -> bool {
        let next = self.list.values().flat_map(|s| [self.end(s), self.end(s) + MARKED]).filter(|&t| t > now).fold(f64::MAX, f64::min);
        if next < f64::MAX {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(next - now));
        }
        self.list.values().any(|s| (0.0..REVEAL).contains(&(now - self.end(s))))
    }

    #[cfg(test)]
    pub fn has(&self, path: &str) -> bool {
        self.list.contains_key(path)
    }

    /// As if the turn had gone quiet: it is over in `left` seconds.
    #[cfg(test)]
    pub fn over_in(&mut self, now: f64, left: f64) {
        self.stirred = now + left - QUIET;
    }

    /// What the patch is drawn from. While one dithers, the patch is drawn every frame anyway.
    pub fn key(&self, now: f64, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        for (p, s) in &self.list {
            let phase = match self.phase(p, now) {
                Some(Phase::Summary(_)) => 1,
                Some(Phase::Revealing(_)) => 2,
                Some(Phase::Marked(_)) => 3,
                None => 0,
            };
            (p, &s.brief.text, phase).hash(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, analyze};

    fn graph(files: &[(&str, &str)]) -> Graph {
        let mut g = Graph::default();
        for (p, src) in files {
            g.nodes.insert(p.to_string(), crate::resolve::NodeInfo { facts: Arc::new(analyze(Lang::Js, src)), problems: vec![], loose: vec![] });
        }
        g
    }

    #[test]
    fn a_turn() {
        let one = graph(&[("a.js", "function a() {}\n")]);
        let two = graph(&[("a.js", "function a() {\n  b();\n}\n")]);
        let three = graph(&[("a.js", "function a() {\n  b();\n  c();\n}\n")]);
        let mut b = Briefs::default();
        let edited = [Change::Edited("a.js".into())];
        b.stir(100.0);
        // Nobody's: a save of the person's own.
        b.changed(&one, &two, &edited, |_| None);
        assert!(b.phase("a.js", 105.0).is_none());
        b.changed(&one, &two, &edited, |_| Some("calls b".into()));
        assert!(matches!(b.phase("a.js", 105.0), Some(Phase::Summary(s)) if s.note == "calls b"));
        // Written again in the same turn: against the file from before it.
        b.stir(108.0);
        b.settle(108.0);
        b.changed(&two, &three, &edited, |_| Some(String::new()));
        let Some(Phase::Summary(s)) = b.phase("a.js", 115.0) else { panic!() };
        assert_eq!((s.brief.text.as_str(), s.note.as_str()), ("changed a() · +4 −1", "calls b"));
        // Quiet: the code comes back, with the lines marked, then without.
        assert!(matches!(b.phase("a.js", 118.2), Some(Phase::Revealing(_))));
        assert!(matches!(b.phase("a.js", 119.0), Some(Phase::Marked(s)) if s.brief.lines.contains(&1)));
        assert!(b.phase("a.js", 200.0).is_none());
        // The next turn starts from the file as it is now, and the one before stays over.
        b.settle(150.0);
        b.stir(150.0);
        assert!(matches!(b.phase("a.js", 150.0), Some(Phase::Marked(_))));
        // Held at the very moment it would end: it goes on.
        b.settle(300.0);
        b.stir(300.0);
        b.changed(&one, &two, &edited, |_| Some(String::new()));
        b.stir(310.01);
        b.settle(310.01);
        assert!(matches!(b.phase("a.js", 311.0), Some(Phase::Summary(_))));
        // A checkout is nobody's thought.
        let many: Vec<Change> = (0..20).map(|k| Change::Edited(format!("{k}.js"))).collect();
        b.changed(&one, &two, &many, |_| Some(String::new()));
        assert_eq!(b.list.len(), 1);
    }
}
