//! A file's own level, under its folder's: its functions as devices, wired by calls (`crate::calls`).
//! The file is a folder of functions there, so the scene draws it as any other level.

use super::*;

/// The level of one file's functions, and the tree in which that file is a folder.
pub struct Calls {
    pub graph: Arc<Graph>,
    pub tree: Tree,
    /// The one class or type all the file's methods belong to, if there is one.
    pub owner: Option<String>,
}

impl App {
    /// A file with functions has a level of its own.
    pub(super) fn has_level(&self, p: &str) -> bool {
        if super::events::apart(p) {
            return !super::events::ends(&self.graph, p).is_empty();
        }
        self.graph.nodes.get(p).is_some_and(|n| !n.facts.funcs.is_empty())
    }

    /// Reads the calls of the file on screen again, or lets them go on a folder's level.
    pub(super) fn read_calls(&mut self) {
        if super::events::apart(&self.level) && self.has_level(&self.level) {
            let graph = Arc::new(super::events::level_of(&self.graph, &self.level));
            let tree = Tree::new(graph.nodes.keys());
            self.calls = Some(Calls { graph, tree, owner: None });
            return;
        }
        self.calls = self.has_level(&self.level).then(|| {
            let graph = Arc::new(crate::calls::level(&self.graph, &self.level));
            let tree = Tree::new(graph.nodes.keys());
            let funcs = &self.graph.nodes[&self.level].facts.funcs;
            let mut owners = funcs.iter().filter_map(|f| f.owner.as_deref());
            let first = owners.next().map(String::from);
            let owner = first.filter(|o| owners.all(|x| x == o));
            Calls { graph, tree, owner }
        });
    }

    /// The level above: a file's folder, or the folder's own.
    pub(super) fn level_up(&self) -> Option<String> {
        match self.calls {
            Some(_) if super::events::apart(&self.level) => Some(self.events_from.clone()),
            Some(_) => Some(self.tree.settle(parent(&self.level))),
            None => self.tree.up(&self.level),
        }
    }

    /// From the top level down to the one on screen.
    pub(super) fn trail(&self) -> Vec<String> {
        match self.calls {
            Some(_) => {
                let mut t = self.tree.trail(&self.tree.settle(parent(&self.level)));
                t.push(self.level.clone());
                t
            }
            None => self.tree.trail(&self.level),
        }
    }

    /// The file a function's device is part of, and the line the function starts on.
    pub(super) fn function_of(&self, i: usize) -> Option<(String, usize)> {
        self.calls.as_ref()?;
        let n = &self.scene.nodes[i];
        let file = parent(&n.id);
        self.graph.nodes.contains_key(file).then(|| (file.to_string(), n.facts.as_ref().map_or(0, |f| f.start)))
    }

    /// The device of the function in `file` that holds `line`, on this level.
    pub(super) fn function_at(&self, file: &str, line: usize) -> Option<(String, usize)> {
        self.calls.as_ref()?;
        let f = self.graph.nodes.get(file)?.facts.funcs.iter().find(|f| (f.first..=f.last).contains(&line))?;
        let id = crate::calls::path(file, f);
        self.scene.index.contains_key(&id).then_some((id, f.first))
    }
}
