//! Deterministic graph data structure shared by the engines.
//!
//! Nodes are canonical string labels, edges live in sorted sets, and edge
//! weights are exact rationals. The implementation is deliberately small: it
//! covers the topology, colour refinement (1-WL), exact backtracking
//! isomorphism, and matrix conversions the engines need.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use num_rational::BigRational;
use num_traits::{One, Zero};
use serde_json::{Value, json};

use crate::linalg::Matrix;
use crate::support::{sha256_hex, structural_fingerprint};

/// Maximum node count for the recursive backtracking searches.
///
/// Beyond this the recursion depth itself would threaten the stack, so the
/// search reports "no result within the envelope" (`None`) instead.
pub const MAX_BACKTRACK_NODES: usize = 512;

/// Simple graph with optional directed edges and exact rational weights.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Graph {
    directed: bool,
    nodes: BTreeSet<String>,
    edges: BTreeSet<(String, String)>,
    weights: BTreeMap<(String, String), BigRational>,
}

impl Graph {
    /// Empty graph.
    pub fn new(directed: bool) -> Self {
        Self {
            directed,
            nodes: BTreeSet::new(),
            edges: BTreeSet::new(),
            weights: BTreeMap::new(),
        }
    }

    /// Whether edges are oriented.
    pub fn is_directed(&self) -> bool {
        self.directed
    }

    /// Add a node.
    pub fn add_node(&mut self, node: impl Into<String>) {
        self.nodes.insert(node.into());
    }

    fn canonical(&self, u: &str, v: &str) -> (String, String) {
        if self.directed || u <= v {
            (u.to_owned(), v.to_owned())
        } else {
            (v.to_owned(), u.to_owned())
        }
    }

    /// Add an edge, canonicalizing orientation for undirected graphs.
    pub fn add_edge(&mut self, u: impl Into<String>, v: impl Into<String>, weight: BigRational) {
        let u = u.into();
        let v = v.into();
        self.nodes.insert(u.clone());
        self.nodes.insert(v.clone());
        let key = self.canonical(&u, &v);
        self.edges.insert(key.clone());
        self.weights.insert(key, weight);
    }

    /// Add an unweighted edge.
    pub fn add_unweighted_edge(&mut self, u: impl Into<String>, v: impl Into<String>) {
        self.add_edge(u, v, BigRational::one());
    }

    /// Sorted node labels.
    pub fn nodes(&self) -> Vec<String> {
        self.nodes.iter().cloned().collect()
    }

    /// Number of nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Sorted canonical edges with their weights.
    pub fn edges(&self) -> Vec<(String, String, BigRational)> {
        self.edges
            .iter()
            .map(|(u, v)| {
                (
                    u.clone(),
                    v.clone(),
                    self.weights
                        .get(&(u.clone(), v.clone()))
                        .cloned()
                        .unwrap_or_else(BigRational::one),
                )
            })
            .collect()
    }

    /// Number of edges.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Whether the edge `u - v` exists.
    pub fn has_edge(&self, u: &str, v: &str) -> bool {
        self.edges.contains(&self.canonical(u, v))
    }

    /// Weight of `u - v`, if present.
    pub fn edge_weight(&self, u: &str, v: &str) -> Option<BigRational> {
        self.weights.get(&self.canonical(u, v)).cloned()
    }

    /// Whether any edge weight differs from one.
    pub fn is_weighted(&self) -> bool {
        self.edges.iter().any(|edge| {
            self.weights
                .get(edge)
                .is_some_and(|weight| !weight.is_one())
        })
    }

    /// Sorted successors of `node` (both directions for undirected graphs).
    pub fn neighbors(&self, node: &str) -> Vec<String> {
        let mut result = BTreeSet::new();
        for (u, v) in &self.edges {
            if u == node {
                result.insert(v.clone());
            }
            if !self.directed && v == node {
                result.insert(u.clone());
            }
        }
        result.into_iter().collect()
    }

    /// Sorted predecessors of `node` (empty for undirected graphs).
    pub fn predecessors(&self, node: &str) -> Vec<String> {
        if !self.directed {
            return Vec::new();
        }
        self.edges
            .iter()
            .filter(|(_, v)| v == node)
            .map(|(u, _)| u.clone())
            .collect()
    }

    /// Undirected degree counting self-loops twice.
    pub fn degree(&self, node: &str) -> usize {
        self.edges
            .iter()
            .filter(|(u, v)| u == node && v == node)
            .count()
            * 2
            + self
                .edges
                .iter()
                .filter(|(u, v)| u != v && (u == node || v == node))
                .count()
    }

    /// Out-degree for directed graphs.
    pub fn out_degree(&self, node: &str) -> usize {
        self.edges.iter().filter(|(u, _)| u == node).count()
    }

    /// In-degree for directed graphs.
    pub fn in_degree(&self, node: &str) -> usize {
        self.edges.iter().filter(|(_, v)| v == node).count()
    }

    /// Sorted undirected degree sequence (in+out for directed graphs).
    pub fn degree_sequence(&self) -> Vec<usize> {
        let mut degrees: Vec<usize> = self
            .nodes
            .iter()
            .map(|node| {
                if self.directed {
                    self.in_degree(node) + self.out_degree(node)
                } else {
                    self.degree(node)
                }
            })
            .collect();
        degrees.sort_unstable();
        degrees
    }

    /// Sorted `(in, out)` degree pairs for directed graphs.
    pub fn directed_degree_sequence(&self) -> Vec<(usize, usize)> {
        let mut degrees: Vec<(usize, usize)> = self
            .nodes
            .iter()
            .map(|node| (self.in_degree(node), self.out_degree(node)))
            .collect();
        degrees.sort_unstable();
        degrees
    }

    /// Weakly connected components (ordinary components when undirected).
    pub fn components(&self) -> Vec<Vec<String>> {
        let mut seen = BTreeSet::new();
        let mut components = Vec::new();
        for start in &self.nodes {
            if !seen.insert(start.clone()) {
                continue;
            }
            let mut component = vec![start.clone()];
            let mut queue = VecDeque::from([start.clone()]);
            while let Some(node) = queue.pop_front() {
                for neighbor in self.neighbors(&node) {
                    if seen.insert(neighbor.clone()) {
                        component.push(neighbor.clone());
                        queue.push_back(neighbor);
                    }
                }
                for predecessor in self.predecessors(&node) {
                    if seen.insert(predecessor.clone()) {
                        component.push(predecessor.clone());
                        queue.push_back(predecessor);
                    }
                }
            }
            component.sort();
            components.push(component);
        }
        components
    }

    /// Whether the undirected graph is bipartite.
    pub fn is_bipartite(&self) -> bool {
        self.odd_cycle().is_none()
    }

    /// Edges of an odd cycle, when one exists (undirected graphs).
    pub fn odd_cycle(&self) -> Option<Vec<(String, String)>> {
        let mut color: BTreeMap<String, i64> = BTreeMap::new();
        let mut parent: BTreeMap<String, Option<String>> = BTreeMap::new();
        for start in &self.nodes {
            if color.contains_key(start) {
                continue;
            }
            color.insert(start.clone(), 0);
            parent.insert(start.clone(), None);
            let mut queue = VecDeque::from([start.clone()]);
            while let Some(u) = queue.pop_front() {
                for v in self.neighbors(&u) {
                    if !color.contains_key(&v) {
                        color.insert(v.clone(), 1 - color[&u]);
                        parent.insert(v.clone(), Some(u.clone()));
                        queue.push_back(v);
                    } else if color[&v] == color[&u] {
                        let path_u = path_to_root(&parent, &u);
                        let positions: BTreeMap<&String, usize> = path_u
                            .iter()
                            .enumerate()
                            .map(|(index, node)| (node, index))
                            .collect();
                        let mut path_v = vec![v.clone()];
                        while !positions.contains_key(path_v.last()?) {
                            let Some(Some(next)) = parent.get(path_v.last()?) else {
                                break;
                            };
                            path_v.push(next.clone());
                        }
                        if !positions.contains_key(path_v.last()?) {
                            continue;
                        }
                        let mut sequence = vec![u.clone(), v.clone()];
                        sequence.extend(path_v.iter().skip(1).cloned());
                        sequence.extend(path_u.iter().rev().skip(1).cloned());
                        let edges: Vec<(String, String)> = sequence
                            .windows(2)
                            .map(|pair| (pair[0].clone(), pair[1].clone()))
                            .collect();
                        if edges.len() % 2 == 1 {
                            return Some(edges);
                        }
                    }
                }
            }
        }
        None
    }

    /// Adjacency matrix in the exact rationals over `nodelist`.
    pub fn adjacency_matrix(&self, nodelist: &[String]) -> Matrix {
        let index: BTreeMap<&String, usize> = nodelist
            .iter()
            .enumerate()
            .map(|(position, node)| (node, position))
            .collect();
        let mut matrix = vec![vec![BigRational::zero(); nodelist.len()]; nodelist.len()];
        for (u, v, weight) in self.edges() {
            if let (Some(&i), Some(&j)) = (index.get(&u), index.get(&v)) {
                matrix[i][j] += &weight;
                if !self.directed && i != j {
                    matrix[j][i] += &weight;
                }
            }
        }
        matrix
    }

    /// Weighted Laplacian `D - A` for undirected graphs.
    pub fn laplacian_matrix(&self) -> Matrix {
        let nodes = self.nodes();
        let adjacency = self.adjacency_matrix(&nodes);
        let n = nodes.len();
        let mut laplacian = vec![vec![BigRational::zero(); n]; n];
        for (i, row) in adjacency.iter().enumerate() {
            let mut degree = BigRational::zero();
            for (j, value) in row.iter().enumerate() {
                if i != j {
                    degree += value;
                }
            }
            laplacian[i][i] = degree;
            for (j, value) in row.iter().enumerate() {
                if i != j {
                    laplacian[i][j] = -value.clone();
                }
            }
        }
        laplacian
    }

    /// Complement graph over the same vertex set.
    pub fn complement(&self) -> Self {
        let mut result = Self::new(self.directed);
        for node in &self.nodes {
            result.add_node(node.clone());
        }
        let nodes: Vec<String> = self.nodes.iter().cloned().collect();
        for (i, u) in nodes.iter().enumerate() {
            for v in &nodes[i + 1..] {
                if !self.has_edge(u, v) && !self.has_edge(v, u) {
                    result.add_unweighted_edge(u.clone(), v.clone());
                }
            }
        }
        if self.directed {
            for u in &nodes {
                for v in &nodes {
                    if u != v && !self.has_edge(u, v) {
                        result.add_unweighted_edge(u.clone(), v.clone());
                    }
                }
            }
        }
        result
    }

    /// Deterministic canonical JSON form.
    ///
    /// Edge weights are part of the canonical form: two graphs with the same
    /// support but different weights must not share a fingerprint.
    pub fn canonical_form(&self) -> String {
        let nodes: Vec<&String> = self.nodes.iter().collect();
        let edges: Vec<Value> = self
            .edges()
            .into_iter()
            .map(|(u, v, weight)| json!([u, v, weight.to_string()]))
            .collect();
        json!({
            "directed": self.directed,
            "nodes": nodes,
            "edges": edges,
        })
        .to_string()
    }

    /// Domain-scoped structural fingerprint of the canonical form.
    pub fn fingerprint(&self) -> String {
        structural_fingerprint(&self.canonical_form(), "graph")
    }

    /// 1-dimensional Weisfeiler-Lehman colour histogram and hash.
    ///
    /// Mirrors the Python implementation: colours start as degrees (in/out
    /// pairs for directed graphs), each round hashes the sorted neighbour
    /// colours, and the final histogram is hashed with SHA-256. Edge weights
    /// participate in the refinement signature, so weighted graphs with the
    /// same support but different weights are separated whenever 1-WL can
    /// separate them.
    pub fn wl1(&self, rounds: usize) -> (BTreeMap<String, usize>, String) {
        if self.nodes.is_empty() {
            return (BTreeMap::new(), crate::support::short_hash("empty_wl1", 16));
        }
        let mut colors: BTreeMap<String, String> = self
            .nodes
            .iter()
            .map(|node| {
                let color = if self.directed {
                    format!("{}:{}", self.in_degree(node), self.out_degree(node))
                } else {
                    self.degree(node).to_string()
                };
                (node.clone(), color)
            })
            .collect();
        for _ in 0..rounds {
            let mut refined = BTreeMap::new();
            for node in &self.nodes {
                let weight_label = |u: &str, v: &str| {
                    self.edge_weight(u, v)
                        .map(|weight| weight.to_string())
                        .unwrap_or_default()
                };
                let mut neighbor_signatures: Vec<String> = if self.directed {
                    let mut signatures: Vec<String> = self
                        .neighbors(node)
                        .iter()
                        .map(|v| format!("out:{}:{}", weight_label(node, v), colors[v]))
                        .collect();
                    signatures.extend(
                        self.predecessors(node)
                            .iter()
                            .map(|u| format!("in:{}:{}", weight_label(u, node), colors[u])),
                    );
                    signatures
                } else {
                    self.neighbors(node)
                        .iter()
                        .map(|v| format!("{}:{}", weight_label(node, v), colors[v]))
                        .collect()
                };
                neighbor_signatures.sort();
                let raw = format!("{}|{}", colors[node], neighbor_signatures.join(","));
                refined.insert(node.clone(), sha256_hex(raw.as_bytes())[..12].to_owned());
            }
            colors = refined;
        }
        let mut histogram: BTreeMap<String, usize> = BTreeMap::new();
        for color in colors.values() {
            *histogram.entry(color.clone()).or_insert(0) += 1;
        }
        let serialized = serde_json::to_string(&histogram).unwrap_or_default();
        (
            histogram,
            sha256_hex(serialized.as_bytes())[..16].to_owned(),
        )
    }

    /// Sorted multiset of edge weights (a necessary isomorphism invariant).
    fn edge_weight_multiset(&self) -> Vec<BigRational> {
        let mut weights: Vec<BigRational> = self
            .edges()
            .into_iter()
            .map(|(_, _, weight)| weight)
            .collect();
        weights.sort();
        weights
    }

    /// Exact graph isomorphism via degree/WL-pruned backtracking.
    ///
    /// Returns a node mapping `self -> other` or `None`. Edge weights are part
    /// of the isomorphism: two graphs with identical support but different
    /// edge weights are never reported isomorphic. The search is capped;
    /// `None` therefore means "no isomorphism found within the budget", never
    /// a proof of non-isomorphism (necessary invariants are checked first).
    pub fn is_isomorphic_to(&self, other: &Self) -> Option<BTreeMap<String, String>> {
        if self.directed != other.directed
            || self.node_count() != other.node_count()
            || self.edge_count() != other.edge_count()
            || self.node_count() > MAX_BACKTRACK_NODES
        {
            return None;
        }
        if self.edge_weight_multiset() != other.edge_weight_multiset() {
            return None;
        }
        if self.degree_sequence() != other.degree_sequence() {
            return None;
        }
        if self.wl1(3).1 != other.wl1(3).1 {
            return None;
        }
        let empty = BTreeMap::new();
        backtrack_isomorphism(self, other, &empty, 200_000, true)
    }

    /// Support-only match: compares topology while ignoring edge weights.
    ///
    /// This is *not* an isomorphism test for weighted graphs; it exists so a
    /// caller can distinguish "same shape, different labels/weights" (a
    /// partial correspondence) from "structurally unrelated". Prefer
    /// [`Self::is_isomorphic_to`] whenever weights matter.
    pub fn support_is_isomorphic_to(&self, other: &Self) -> Option<BTreeMap<String, String>> {
        if self.directed != other.directed
            || self.node_count() != other.node_count()
            || self.edge_count() != other.edge_count()
            || self.degree_sequence() != other.degree_sequence()
            || self.node_count() > MAX_BACKTRACK_NODES
        {
            return None;
        }
        let empty = BTreeMap::new();
        backtrack_isomorphism(self, other, &empty, 200_000, false)
    }

    /// Subgraph embedding of `pattern` into `self` (injective, edge
    /// preserving with equal edge weights, not necessarily induced).
    ///
    /// Returns a mapping `pattern -> self` or `None` within the search budget.
    pub fn subgraph_embedding(&self, pattern: &Self) -> Option<BTreeMap<String, String>> {
        if pattern.node_count() > self.node_count()
            || pattern.directed != self.directed
            || pattern.node_count() > MAX_BACKTRACK_NODES
        {
            return None;
        }
        backtrack_embedding(self, pattern, 200_000)
    }
}

pub fn path_to_root(parent: &BTreeMap<String, Option<String>>, start: &str) -> Vec<String> {
    let mut path = vec![start.to_owned()];
    while let Some(node) = path.last() {
        match parent.get(node) {
            Some(Some(next)) => path.push(next.clone()),
            _ => break,
        }
    }
    path
}

fn next_unmapped(graph: &Graph, mapping: &BTreeMap<String, String>) -> Option<String> {
    graph
        .nodes
        .iter()
        .filter(|node| !mapping.contains_key(*node))
        .max_by_key(|node| (graph.degree(node), std::cmp::Reverse((*node).clone())))
        .cloned()
}

/// Compare one ordered edge pair under a candidate node mapping.
///
/// Missing edges correspond to missing edges; existing edges must have equal
/// weights when `respect_weights` is set.
#[allow(clippy::too_many_arguments)]
fn edges_correspond(
    source: &Graph,
    source_tail: &str,
    source_head: &str,
    target: &Graph,
    target_tail: &str,
    target_head: &str,
    respect_weights: bool,
) -> bool {
    match (
        source.edge_weight(source_tail, source_head),
        target.edge_weight(target_tail, target_head),
    ) {
        (None, None) => true,
        (Some(source_weight), Some(target_weight)) => {
            !respect_weights || source_weight == target_weight
        }
        _ => false,
    }
}

fn backtrack_isomorphism(
    source: &Graph,
    target: &Graph,
    mapping: &BTreeMap<String, String>,
    budget: usize,
    respect_weights: bool,
) -> Option<BTreeMap<String, String>> {
    if mapping.len() == source.node_count() {
        return Some(mapping.clone());
    }
    if budget == 0 {
        return None;
    }
    let used: BTreeSet<&String> = mapping.values().collect();
    let node = next_unmapped(source, mapping)?;
    for candidate in &target.nodes {
        if used.contains(candidate) || target.degree(candidate) != source.degree(&node) {
            continue;
        }
        // Self-loops are not covered by the pairwise loop below.
        if !edges_correspond(
            source,
            &node,
            &node,
            target,
            candidate,
            candidate,
            respect_weights,
        ) {
            continue;
        }
        let mut consistent = true;
        for (mapped_source, mapped_target) in mapping {
            if !edges_correspond(
                source,
                &node,
                mapped_source,
                target,
                candidate,
                mapped_target,
                respect_weights,
            ) {
                consistent = false;
                break;
            }
            // For directed graphs the reverse orientation is a separate edge.
            if source.directed
                && !edges_correspond(
                    source,
                    mapped_source,
                    &node,
                    target,
                    mapped_target,
                    candidate,
                    respect_weights,
                )
            {
                consistent = false;
                break;
            }
        }
        if !consistent {
            continue;
        }
        let mut extended = mapping.clone();
        extended.insert(node.clone(), candidate.clone());
        if let Some(solution) =
            backtrack_isomorphism(source, target, &extended, budget - 1, respect_weights)
        {
            return Some(solution);
        }
    }
    None
}

fn backtrack_embedding(
    host: &Graph,
    pattern: &Graph,
    budget: usize,
) -> Option<BTreeMap<String, String>> {
    fn search(
        host: &Graph,
        pattern: &Graph,
        mapping: &mut BTreeMap<String, String>,
        used: &mut BTreeSet<String>,
        budget: &mut usize,
    ) -> bool {
        if mapping.len() == pattern.node_count() {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let Some(node) = pattern
            .nodes
            .iter()
            .find(|node| !mapping.contains_key(*node))
            .cloned()
        else {
            return false;
        };
        for candidate in &host.nodes {
            if used.contains(candidate) {
                continue;
            }
            if host.degree(candidate) < pattern.degree(&node) {
                continue;
            }
            // A self-loop in the pattern must be a self-loop of equal weight.
            if !edges_correspond(pattern, &node, &node, host, candidate, candidate, true) {
                continue;
            }
            let consistent =
                pattern
                    .neighbors(&node)
                    .iter()
                    .all(|neighbor| match mapping.get(neighbor) {
                        Some(mapped) => edges_correspond(
                            pattern, &node, neighbor, host, candidate, mapped, true,
                        ),
                        None => true,
                    })
                    && pattern.predecessors(&node).iter().all(|neighbor| {
                        match mapping.get(neighbor) {
                            Some(mapped) => edges_correspond(
                                pattern, neighbor, &node, host, mapped, candidate, true,
                            ),
                            None => true,
                        }
                    });
            if !consistent {
                continue;
            }
            mapping.insert(node.clone(), candidate.clone());
            used.insert(candidate.clone());
            if search(host, pattern, mapping, used, budget) {
                return true;
            }
            mapping.remove(&node);
            used.remove(candidate);
        }
        false
    }

    let mut mapping = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut remaining = budget;
    if search(host, pattern, &mut mapping, &mut used, &mut remaining) {
        Some(mapping)
    } else {
        None
    }
}

/// Number of spanning trees of a connected undirected graph (Matrix-Tree).
pub fn spanning_tree_count(graph: &Graph) -> Option<BigRational> {
    if graph.directed || graph.node_count() < 2 {
        return None;
    }
    let laplacian = graph.laplacian_matrix();
    let cofactor: Matrix = laplacian[1..].iter().map(|row| row[1..].to_vec()).collect();
    crate::linalg::determinant(&cofactor)
}

/// Build a graph from an exact adjacency matrix.
pub fn from_adjacency(matrix: &Matrix, directed: bool) -> Graph {
    let mut graph = Graph::new(directed);
    let n = matrix.len();
    for index in 0..n {
        graph.add_node(index.to_string());
    }
    for (i, row) in matrix.iter().enumerate() {
        for (j, value) in row.iter().enumerate() {
            if value.is_zero() {
                continue;
            }
            if directed || i <= j {
                graph.add_edge(i.to_string(), j.to_string(), value.clone());
            }
        }
    }
    graph
}

/// Convert a JSON value (integer or decimal string) to an exact rational.
pub fn json_to_rational(value: &Value) -> Option<BigRational> {
    match value {
        Value::Number(number) => crate::support::json_number_rational(number),
        Value::String(text) => crate::support::parse_decimal_rational(text),
        _ => None,
    }
}

/// Convert an exact rational to a JSON number when integral, else to a
/// `"numer/denom"` string (JSON has no exact rational type).
pub fn rational_to_json(value: &BigRational) -> Value {
    if value.is_integer() {
        let integer = value.to_integer();
        if let Ok(converted) = integer.to_string().parse::<i64>() {
            return json!(converted);
        }
        return Value::String(integer.to_string());
    }
    Value::String(format!("{}/{}", value.numer(), value.denom()))
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;

    fn path_graph(n: usize) -> Graph {
        let mut graph = Graph::new(false);
        for index in 0..n {
            graph.add_node(index.to_string());
        }
        for index in 0..n.saturating_sub(1) {
            graph.add_unweighted_edge(index.to_string(), (index + 1).to_string());
        }
        graph
    }

    #[test]
    fn builds_canonical_forms_and_fingerprints() {
        let mut graph = Graph::new(false);
        graph.add_unweighted_edge("b", "a");
        let other = {
            let mut graph = Graph::new(false);
            graph.add_unweighted_edge("a", "b");
            graph
        };
        assert_eq!(graph, other);
        assert_eq!(graph.canonical_form(), other.canonical_form());
        assert_eq!(graph.fingerprint(), other.fingerprint());
        assert!(graph.canonical_form().contains("\"a\""));
    }

    #[test]
    fn degrees_components_and_bipartiteness() {
        let graph = path_graph(4);
        assert_eq!(graph.degree_sequence(), vec![1, 1, 2, 2]);
        assert_eq!(
            graph.components(),
            vec![vec![
                "0".to_owned(),
                "1".to_owned(),
                "2".to_owned(),
                "3".to_owned()
            ]]
        );
        assert!(graph.is_bipartite());
        let mut triangle = Graph::new(false);
        triangle.add_unweighted_edge("a", "b");
        triangle.add_unweighted_edge("b", "c");
        triangle.add_unweighted_edge("c", "a");
        assert!(!triangle.is_bipartite());
        let cycle = triangle.odd_cycle().unwrap();
        assert_eq!(cycle.len(), 3);
    }

    #[test]
    fn wl1_is_stable_under_relabelling_and_refines_degrees() {
        // 1-WL cannot separate 2-regular C6 from 2 * K3: both refine to one
        // colour class of size 6. It must, however, be invariant under
        // relabelling and separate graphs with different degree sequences.
        let mut c6 = Graph::new(false);
        for index in 0..6 {
            c6.add_unweighted_edge(index.to_string(), ((index + 1) % 6).to_string());
        }
        let mut relabelled = Graph::new(false);
        let labels = ["v0", "v1", "v2", "v3", "v4", "v5"];
        for index in 0..6 {
            relabelled.add_unweighted_edge(labels[index], labels[(index + 1) % 6]);
        }
        assert_eq!(c6.wl1(3).1, relabelled.wl1(3).1);
        assert_eq!(c6.wl1(3).0.values().sum::<usize>(), 6);

        let mut two_triangles = Graph::new(false);
        for start in [0, 3] {
            for offset in 0..3 {
                two_triangles.add_unweighted_edge(
                    (start + offset).to_string(),
                    (start + (offset + 1) % 3).to_string(),
                );
            }
        }
        assert_eq!(c6.degree_sequence(), two_triangles.degree_sequence());
        // 1-WL cannot separate two d-regular graphs: this is a necessary
        // invariant, not an isomorphism test. The exact backtracking search
        // must still reject them.
        assert_eq!(c6.wl1(3).1, two_triangles.wl1(3).1);
        assert!(c6.is_isomorphic_to(&c6.clone()).is_some());
        assert!(c6.is_isomorphic_to(&two_triangles).is_none());

        let path = path_graph(4);
        assert_ne!(c6.wl1(3).1, path.wl1(3).1);
    }

    #[test]
    fn isomorphism_handles_relabelled_graphs() {
        let graph = path_graph(5);
        let mut relabelled = Graph::new(false);
        for new in ["w", "x", "y", "z", "q"] {
            relabelled.add_node(new);
        }
        for index in 0..4 {
            let labels = ["w", "x", "y", "z", "q"];
            relabelled.add_unweighted_edge(labels[index], labels[index + 1]);
        }
        let mapping = graph.is_isomorphic_to(&relabelled).unwrap();
        assert_eq!(mapping.len(), 5);
        assert_eq!(mapping["0"], "w");
        assert_eq!(mapping["4"], "q");
    }

    #[test]
    fn backtracking_is_bounded_by_graph_size() {
        let large = path_graph(MAX_BACKTRACK_NODES + 1);
        assert!(large.is_isomorphic_to(&large.clone()).is_none());
        assert!(large.support_is_isomorphic_to(&large.clone()).is_none());
        let small = path_graph(20);
        assert!(small.is_isomorphic_to(&small.clone()).is_some());
        assert!(small.subgraph_embedding(&path_graph(5)).is_some());
        let oversized_pattern = path_graph(MAX_BACKTRACK_NODES + 1);
        assert!(
            path_graph(MAX_BACKTRACK_NODES + 2)
                .subgraph_embedding(&oversized_pattern)
                .is_none()
        );
    }

    #[test]
    fn weighted_isomorphism_respects_edge_weights() {
        let weight = |value: i64| BigRational::from_integer(BigInt::from(value));
        let mut first = Graph::new(false);
        first.add_edge("a", "b", weight(2));
        first.add_edge("b", "c", BigRational::one());
        let mut different_weights = Graph::new(false);
        different_weights.add_edge("x", "y", weight(3));
        different_weights.add_edge("y", "z", BigRational::one());
        // Identical support but distinct weights: never isomorphic.
        assert!(first.is_isomorphic_to(&different_weights).is_none());
        assert_ne!(first.wl1(3).1, different_weights.wl1(3).1);
        assert_ne!(first.fingerprint(), different_weights.fingerprint());
        // The explicitly support-only comparison still sees the same shape.
        assert!(first.support_is_isomorphic_to(&different_weights).is_some());
        // Equal weights under a relabelling are isomorphic.
        let mut equal_weights = Graph::new(false);
        equal_weights.add_edge("x", "y", weight(2));
        equal_weights.add_edge("y", "z", BigRational::one());
        assert!(first.is_isomorphic_to(&equal_weights).is_some());

        // Exercise the backtracking weight check directly (bypassing WL).
        let mut two = Graph::new(false);
        two.add_edge("a", "b", weight(2));
        let mut other_two = Graph::new(false);
        other_two.add_edge("a", "b", weight(3));
        let empty = BTreeMap::new();
        assert!(backtrack_isomorphism(&two, &other_two, &empty, 1_000, true).is_none());
        assert!(backtrack_isomorphism(&two, &other_two, &empty, 1_000, false).is_some());
    }

    #[test]
    fn self_loop_and_embedding_weights_are_exact() {
        let weight = |value: i64| BigRational::from_integer(BigInt::from(value));
        let mut looped = Graph::new(false);
        looped.add_edge("a", "a", weight(2));
        let mut same_support = Graph::new(false);
        same_support.add_edge("b", "b", weight(5));
        assert!(looped.is_isomorphic_to(&same_support).is_none());
        let mut equal = Graph::new(false);
        equal.add_edge("b", "b", weight(2));
        assert!(looped.is_isomorphic_to(&equal).is_some());

        let mut host = Graph::new(false);
        host.add_edge("a", "b", weight(2));
        host.add_edge("b", "c", BigRational::one());
        let mut matching = Graph::new(false);
        matching.add_edge("u", "v", weight(2));
        assert!(host.subgraph_embedding(&matching).is_some());
        let mut mismatched = Graph::new(false);
        mismatched.add_edge("u", "v", weight(5));
        assert!(host.subgraph_embedding(&mismatched).is_none());
    }

    #[test]
    fn directed_isomorphism_preserves_orientation_and_weights() {
        let weight = |value: i64| BigRational::from_integer(BigInt::from(value));
        let mut chain = Graph::new(true);
        chain.add_edge("a", "b", weight(2));
        chain.add_edge("b", "c", BigRational::one());
        let mut relabelled = Graph::new(true);
        relabelled.add_edge("x", "y", weight(2));
        relabelled.add_edge("y", "z", BigRational::one());
        assert!(chain.is_isomorphic_to(&relabelled).is_some());

        // Same underlying undirected support, opposite orientation.
        let mut reversed = Graph::new(true);
        reversed.add_edge("b", "a", weight(2));
        reversed.add_edge("c", "b", BigRational::one());
        // A directed path with reversed arcs is isomorphic when unweighted...
        let mut plain = Graph::new(true);
        plain.add_unweighted_edge("a", "b");
        plain.add_unweighted_edge("b", "c");
        let mut plain_reversed = Graph::new(true);
        plain_reversed.add_unweighted_edge("b", "a");
        plain_reversed.add_unweighted_edge("c", "b");
        assert!(plain.is_isomorphic_to(&plain_reversed).is_some());
        // ...but the weight attached to each arc breaks the correspondence here.
        assert!(chain.is_isomorphic_to(&reversed).is_none());
        let mut in_star = Graph::new(true);
        in_star.add_edge("x", "y", weight(2));
        in_star.add_edge("z", "y", BigRational::one());
        assert!(chain.is_isomorphic_to(&in_star).is_none());

        let mut weight_changed = Graph::new(true);
        weight_changed.add_edge("x", "y", weight(7));
        weight_changed.add_edge("y", "z", BigRational::one());
        assert!(chain.is_isomorphic_to(&weight_changed).is_none());
    }

    #[test]
    fn subgraph_embedding_finds_paths_and_rejects_large_patterns() {
        let host = path_graph(5);
        let pattern = path_graph(3);
        let embedding = host.subgraph_embedding(&pattern).unwrap();
        assert_eq!(embedding.len(), 3);
        let invalid = path_graph(7);
        assert!(host.subgraph_embedding(&invalid).is_none());
    }

    #[test]
    fn matrices_and_spanning_trees() {
        let graph = path_graph(2);
        let adjacency = graph.adjacency_matrix(&graph.nodes());
        assert_eq!(
            adjacency,
            vec![
                vec![BigRational::zero(), BigRational::one()],
                vec![BigRational::one(), BigRational::zero()]
            ]
        );
        assert_eq!(spanning_tree_count(&graph).unwrap(), BigRational::one());
        let cycle = {
            let mut graph = Graph::new(false);
            for index in 0..3 {
                graph.add_unweighted_edge(index.to_string(), ((index + 1) % 3).to_string());
            }
            graph
        };
        assert_eq!(
            spanning_tree_count(&cycle).unwrap(),
            BigRational::from_integer(BigInt::from(3))
        );
    }

    #[test]
    fn complements_are_involutions() {
        let graph = path_graph(3);
        let complement = graph.complement();
        assert_eq!(complement.edge_count(), 1);
        assert_eq!(complement.complement(), {
            let mut expected = Graph::new(false);
            for index in 0..3 {
                expected.add_node(index.to_string());
            }
            expected.add_unweighted_edge("0", "1");
            expected.add_unweighted_edge("1", "2");
            expected
        });
    }
}
