//! Graph algorithms of the ontology (annex A3): pure Rust over a subgraph
//! loaded by the backend, testable without a database.
//! The store side is `services::ontology::graph` in the backend.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use petgraph::algo::{is_cyclic_directed, kosaraju_scc};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use petgraph::Direction::{Incoming, Outgoing};

use super::REL_SAME_AS;

/// A directed edge `source → target` labelled with its link type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub link_type: String,
}

/// An in-memory subgraph, nodes keyed by object id.
#[derive(Debug, Default)]
pub struct Subgraph {
    graph: DiGraph<String, String>,
    index: HashMap<String, NodeIndex>,
}

impl Subgraph {
    pub fn new(edges: &[Edge]) -> Self {
        let mut g = Self::default();
        for e in edges {
            let a = g.node(&e.source);
            let b = g.node(&e.target);
            g.graph.add_edge(a, b, e.link_type.clone());
        }
        g
    }

    fn node(&mut self, id: &str) -> NodeIndex {
        if let Some(i) = self.index.get(id) {
            return *i;
        }
        let i = self.graph.add_node(id.to_string());
        self.index.insert(id.to_string(), i);
        i
    }

    /// Shortest path (fewest links) from `from` to `to`, links followed in
    /// both directions; the ids along the path, ends included.
    pub fn shortest_path(&self, from: &str, to: &str) -> Option<Vec<String>> {
        self.nearest_path(&[from.to_string()], to)
    }

    /// Shortest path to `to` from the nearest of `starts`, links followed in
    /// both directions; the ids along the path, ends included. An edge labelled
    /// `same_as` costs nothing: both ends are one real entity (D1404).
    pub fn nearest_path(&self, starts: &[String], to: &str) -> Option<Vec<String>> {
        let target = *self.index.get(to)?;
        let starts: HashSet<NodeIndex> = starts
            .iter()
            .filter_map(|s| self.index.get(s).copied())
            .collect();
        // Walked from the target, so following the parents gives the path in order.
        // Free edges go to the front of the queue, so the nearest start leaves it first.
        let mut best = HashMap::from([(target, (0u32, target))]);
        let mut queue = VecDeque::from([target]);
        while let Some(n) = queue.pop_front() {
            if starts.contains(&n) {
                let (mut path, mut at) = (vec![self.graph[n].clone()], n);
                while at != target {
                    at = best[&at].1;
                    path.push(self.graph[at].clone());
                }
                return Some(path);
            }
            let cost = best[&n].0;
            for e in self
                .graph
                .edges_directed(n, Outgoing)
                .chain(self.graph.edges_directed(n, Incoming))
            {
                let next = match e.source() == n {
                    true => e.target(),
                    false => e.source(),
                };
                let free = e.weight() == REL_SAME_AS;
                let cost = cost + u32::from(!free);
                if best.get(&next).is_some_and(|(c, _)| *c <= cost) {
                    continue;
                }
                best.insert(next, (cost, n));
                match free {
                    true => queue.push_front(next),
                    false => queue.push_back(next),
                }
            }
        }
        None
    }

    pub fn has_cycle(&self) -> bool {
        is_cyclic_directed(&self.graph)
    }

    /// Strongly connected components with more than one node (the cycles).
    pub fn cycles(&self) -> Vec<BTreeSet<String>> {
        kosaraju_scc(&self.graph)
            .into_iter()
            .filter(|c| c.len() > 1)
            .map(|c| c.into_iter().map(|n| self.graph[n].clone()).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str, t: &str) -> Edge {
        Edge {
            source: s.into(),
            target: t.into(),
            link_type: "feeds".into(),
        }
    }

    #[test]
    fn paths() {
        // pump → valve → tank ; sensor → pump ; tank → line
        let g = Subgraph::new(&[
            e("pump", "valve"),
            e("valve", "tank"),
            e("sensor", "pump"),
            e("tank", "line"),
        ]);
        assert_eq!(
            g.shortest_path("sensor", "line").unwrap(),
            ["sensor", "pump", "valve", "tank", "line"]
        );
        // Undirected: line back to sensor.
        assert_eq!(g.shortest_path("line", "sensor").unwrap().len(), 5);
        assert!(g.shortest_path("pump", "nowhere").is_none());
        assert!(!g.has_cycle());
    }

    #[test]
    fn nearest_path_starts_from_the_closest_start() {
        let g = Subgraph::new(&[e("far", "a"), e("a", "b"), e("b", "end"), e("near", "end")]);
        let starts = ["far", "near", "unknown"].map(String::from);
        assert_eq!(g.nearest_path(&starts, "end").unwrap(), ["near", "end"]);
        assert!(g.nearest_path(&["unknown".to_string()], "end").is_none());
    }

    #[test]
    fn going_to_another_record_of_the_same_entity_is_free() {
        let same = |s: &str, t: &str| Edge {
            link_type: REL_SAME_AS.into(),
            ..e(s, t)
        };
        // Two real links through three records of one person, against three direct ones.
        let g = Subgraph::new(&[
            e("car", "p1"),
            same("p1", "p2"),
            same("p3", "p2"),
            e("p3", "house"),
            e("car", "x"),
            e("x", "y"),
            e("y", "house"),
        ]);
        assert_eq!(
            g.shortest_path("car", "house").unwrap(),
            ["car", "p1", "p2", "p3", "house"]
        );
    }

    #[test]
    fn cycles_are_found() {
        let g = Subgraph::new(&[e("a", "b"), e("b", "c"), e("c", "a"), e("c", "d")]);
        assert!(g.has_cycle());
        assert_eq!(g.cycles(), vec![["a", "b", "c"].map(String::from).into()]);
    }
}
