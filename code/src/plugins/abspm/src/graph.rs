//! From the declared specs to a plugin graph: names resolved, dependencies
//! linked (and added when only named), laziness decided, cycles cut, and
//! the startup order fixed. Pure data: no Neovim, no filesystem.

use std::collections::HashMap;

use crate::spec::{self, Spec};

#[derive(Debug)]
pub struct Node {
    pub spec: Spec,
    /// Loaded before this one.
    pub deps: Vec<usize>,
    pub lazy: bool,
    /// Added because another plugin depends on it, not declared itself.
    pub implicit: bool,
}

#[derive(Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub index: HashMap<String, usize>,
    /// Problems with the specs; the graph is still usable without the
    /// offending parts.
    pub errors: Vec<String>,
    /// Every name declared, also of plugins left out (disabled, `cond`):
    /// their lockfile entries are kept.
    pub declared: std::collections::HashSet<String>,
}

impl Graph {
    pub fn resolve(specs: Vec<Spec>) -> Graph {
        let mut g = Graph::default();
        // Each condition is checked once. A disabled spec leaves out only
        // itself: another, enabled spec of the same name still counts.
        let off: Vec<bool> = specs.iter().map(|s| !s.enabled || s.when.is_some_and(|cond| !cond())).collect();
        let on: std::collections::HashSet<String> =
            specs.iter().zip(&off).filter(|(_, off)| !**off).map(|(s, _)| s.name.clone()).collect();
        let disabled: Vec<String> = specs
            .iter()
            .zip(&off)
            .filter(|(s, off)| **off && !on.contains(&s.name))
            .map(|(s, _)| s.name.clone())
            .collect();

        g.declared = specs.iter().map(|s| s.name.clone()).collect();
        for (spec, off) in specs.into_iter().zip(off) {
            if off {
                continue;
            }
            if let Some(&id) = g.index.get(&spec.name) {
                // As lazy.nvim: a plugin named in several places is one plugin.
                // Its own (top-level) spec wins over one nested in another's
                // `dependencies`; of two nested ones, the one with config.
                let old = &g.nodes[id].spec;
                let replace = match (old.nested, spec.nested) {
                    (true, false) => true,
                    (false, false) => {
                        g.errors.push(format!("`{}` is declared twice; the first one is used", spec.name));
                        false
                    },
                    (true, true) => old.config.is_none() && spec.config.is_some(),
                    (false, true) => false,
                };
                if replace {
                    let lazy = g.laziness(&spec, false);
                    g.nodes[id] = Node { spec, deps: Vec::new(), lazy, implicit: false };
                }
                continue;
            }
            g.add(spec, false);
        }

        // Link dependencies; `owner/repo` names not declared become plugins.
        let mut i = 0;
        while i < g.nodes.len() {
            let deps = g.nodes[i].spec.deps.clone();
            for dep in &deps {
                let name = spec::name_of(dep);
                if disabled.contains(&name) {
                    continue;
                }
                // `owner/repo` of a plugin declared under another name.
                let by_source = || {
                    let url = spec::url_of(dep);
                    g.nodes.iter().position(|n| matches!(&n.spec.source, spec::Source::Git(u) if *u == url))
                };
                let id = match g.index.get(&name).copied().or_else(|| dep.contains('/').then(by_source).flatten()) {
                    Some(id) => id,
                    None if dep.contains('/') => g.add(spec::plugin(dep), true),
                    None => {
                        let who = &g.nodes[i].spec.name;
                        g.errors.push(format!("`{who}` depends on `{dep}`, which is not declared"));
                        continue;
                    },
                };
                if id == i {
                    continue;
                }
                if !g.nodes[i].deps.contains(&id) {
                    g.nodes[i].deps.push(id);
                }
            }
            i += 1;
        }
        g.cut_cycles();
        g
    }

    /// Eager unless asked; an undeclared dependency loads with its parent,
    /// and so does one nested in another spec's `dependencies` unless it
    /// says otherwise.
    fn laziness(&mut self, spec: &Spec, implicit: bool) -> bool {
        let lazy = spec.lazy.unwrap_or(implicit || spec.nested);
        if !lazy && spec.has_triggers() {
            self.errors.push(format!(
                "`{}` has load triggers but loads at startup: add .lazy(true) to load it on them, or drop them",
                spec.name
            ));
        }
        lazy
    }

    fn add(&mut self, spec: Spec, implicit: bool) -> usize {
        let lazy = self.laziness(&spec, implicit);
        let id = self.nodes.len();
        self.index.insert(spec.name.clone(), id);
        self.nodes.push(Node { spec, deps: Vec::new(), lazy, implicit });
        id
    }

    /// Drop the dependency edges that close a cycle (reported).
    fn cut_cycles(&mut self) {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            Open,
            Done,
        }
        fn visit(g: &mut Graph, n: usize, marks: &mut [Mark]) {
            marks[n] = Mark::Open;
            let mut k = 0;
            while k < g.nodes[n].deps.len() {
                let d = g.nodes[n].deps[k];
                match marks[d] {
                    Mark::Open => {
                        let (a, b) = (&g.nodes[n].spec.name, &g.nodes[d].spec.name);
                        g.errors.push(format!("dependency cycle: `{a}` → `{b}`; that edge is ignored"));
                        g.nodes[n].deps.remove(k);
                        continue;
                    },
                    Mark::New => visit(g, d, marks),
                    Mark::Done => {},
                }
                k += 1;
            }
            marks[n] = Mark::Done;
        }
        let mut marks = vec![Mark::New; self.nodes.len()];
        for n in 0..self.nodes.len() {
            if marks[n] == Mark::New {
                visit(self, n, &mut marks);
            }
        }
    }

    /// The plugins to load at startup: highest priority first, then in
    /// declaration order.
    pub fn startup_order(&self) -> Vec<usize> {
        let mut eager: Vec<usize> = (0..self.nodes.len()).filter(|&i| !self.nodes[i].lazy).collect();
        eager.sort_by_key(|&i| std::cmp::Reverse(self.nodes[i].spec.priority));
        eager
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lazy::Lazy;
    use crate::spec::plugin;

    fn names(g: &Graph, ids: &[usize]) -> Vec<String> {
        ids.iter().map(|&i| g.nodes[i].spec.name.clone()).collect()
    }

    #[test]
    fn deps_laziness_and_order() {
        let g = Graph::resolve(vec![
            plugin("a/ui").deps(&["a/lib", "helper"]).lazy(Lazy::new().event(&["VeryLazy"])),
            plugin("a/helper").lazy(true),
            plugin("a/theme").priority(1000),
            plugin("a/tree"),
            plugin("a/off").enabled(false),
            plugin("a/not-here").when(|| false),
            plugin("a/here").when(|| true).lazy(true),
            plugin("a/uses-off").deps(&["a/off"]),
            // Declared twice, once disabled: the enabled one stays.
            plugin("a/twice").enabled(false),
            plugin("a/twice").priority(7),
        ]);
        assert!(g.errors.is_empty(), "{:?}", g.errors);
        let ui = g.index["ui"];
        assert_eq!(names(&g, &g.nodes[ui].deps), ["lib", "helper"]);
        assert!(g.nodes[g.index["lib"]].implicit && g.nodes[g.index["lib"]].lazy);
        assert!(g.nodes[ui].lazy);
        assert!(!g.index.contains_key("off"));
        assert!(!g.index.contains_key("not-here") && g.index.contains_key("here"));
        assert_eq!(g.nodes[g.index["twice"]].spec.priority, 7);
        assert_eq!(names(&g, &g.startup_order()), ["theme", "tree", "uses-off", "twice"]);
    }

    #[test]
    fn eager_unless_marked_lazy() {
        let g = Graph::resolve(vec![
            plugin("a/plain"),
            plugin("a/lazy").lazy(true),
            plugin("a/forgot").lazy(Lazy::new().ft(&["lua"]).enable(false)),
        ]);
        assert!(!g.nodes[g.index["plain"]].lazy);
        assert!(g.nodes[g.index["lazy"]].lazy);
        // Laziness switched off with triggers still written: eager, reported.
        assert!(!g.nodes[g.index["forgot"]].lazy);
        assert_eq!(g.errors.len(), 1);
        assert!(g.errors[0].contains("forgot") && g.errors[0].contains(".lazy(true)"));
    }

    #[test]
    fn one_plugin_named_in_several_places() {
        let nested = |s: Spec| Spec { nested: true, ..s };
        let g = Graph::resolve(vec![
            // Nested first, then its own spec: its own spec wins, no error.
            nested(plugin("a/lib")),
            plugin("a/lib").priority(9),
            // Two nested copies: the configured one.
            nested(plugin("a/two")),
            nested(plugin("a/two").config(crate::spec::Chunk { name: "x", file: "x", line: 1, code: String::new })),
            // `owner/repo` of a plugin declared under another name: that plugin.
            plugin("a/renamed").name("mine"),
            plugin("a/user").deps(&["a/renamed"]),
        ]);
        assert!(g.errors.is_empty(), "{:?}", g.errors);
        assert_eq!(g.nodes[g.index["lib"]].spec.priority, 9);
        assert!(!g.nodes[g.index["lib"]].lazy);
        assert!(g.nodes[g.index["two"]].spec.config.is_some());
        assert_eq!(names(&g, &g.nodes[g.index["user"]].deps), ["mine"]);
        assert!(!g.index.contains_key("renamed"));
        assert!(g.declared.contains("lib"));
    }

    #[test]
    fn reports_unknown_duplicate_and_cycles() {
        let g = Graph::resolve(vec![
            plugin("a/x").deps(&["y"]),
            plugin("a/y").deps(&["x"]),
            plugin("a/x"),
            plugin("a/z").deps(&["nowhere"]),
        ]);
        assert_eq!(g.errors.len(), 3, "{:?}", g.errors);
        assert!(g.errors.iter().any(|e| e.contains("twice")));
        assert!(g.errors.iter().any(|e| e.contains("cycle")));
        assert!(g.errors.iter().any(|e| e.contains("nowhere")));
        // One edge of the cycle survives.
        assert_eq!(g.nodes[g.index["x"]].deps.len() + g.nodes[g.index["y"]].deps.len(), 1);
    }
}
