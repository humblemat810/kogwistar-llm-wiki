//! Gremlin bounded subset parser and executor.
//! Mirrors Python `src/gremlin_parser.py`.
//! PYTHON_PARITY_V1: rust=rust/crates/kogwistar-llm-wiki-port/src/graph/gremlin.rs; python=src/gremlin_parser.py

use crate::graph::GraphQuery;

use std::collections::BTreeSet;

/// Steps that are explicitly rejected (fail-closed).
const UNSUPPORTED_STEPS: &[&str] = &["repeat", "until", "times"];
/// All supported steps.
const SUPPORTED_STEPS: &[&str] = &["out", "in", "both", "outE", "inE", "bothE"];

/// Error raised for unsupported or malformed Gremlin traversals.
#[derive(Debug, thiserror::Error)]
pub enum GremlinParseError {
    #[error("query must be a string")]
    NotAString,
    #[error("empty gremlin query")]
    EmptyQuery,
    #[error("query must start with g.")]
    MissingPrefix,
    #[error("expected g.V(\"id\") start")]
    MissingVertexStart,
    #[error("expected '.' at position {0}")]
    ExpectedDot(usize),
    #[error("unterminated step")]
    UnterminatedStep,
    #[error("unterminated step args")]
    UnterminatedStepArgs,
    #[error("unsupported gremlin step: {0}")]
    UnsupportedStep(String),
    #[error("unknown gremlin step: {0}")]
    UnknownStep(String),
    #[error("no traversal steps after g.V(\"id\")")]
    NoSteps,
}

/// A single Gremlin traversal step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GremlinStep {
    pub step: String,
    pub args: Vec<String>,
}

/// A parsed Gremlin traversal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GremlinTraversal {
    pub start_id: String,
    pub steps: Vec<GremlinStep>,
}

/// Parse a bounded Gremlin traversal into a [`GremlinTraversal`].
///
/// Supports `g.V("id").step1().step2()` where step is one of
/// {out, in, both, outE, inE, bothE}.
/// Fail-closed: any unsupported step returns [`GremlinParseError`].
pub fn parse_gremlin(query: &str) -> Result<GremlinTraversal, GremlinParseError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(GremlinParseError::EmptyQuery);
    }
    if !q.starts_with("g.") {
        return Err(GremlinParseError::MissingPrefix);
    }
    let rest = &q[2..];

    let m_vertex = regex_captures(rest);
    let (start_id, tail) = match m_vertex {
        Some((sid, tail)) => (sid, tail),
        None => return Err(GremlinParseError::MissingVertexStart),
    };

    let mut steps = Vec::new();
    let mut i = 0;
    let tail_chars: Vec<char> = tail.chars().collect();

    while i < tail_chars.len() {
        if tail_chars[i] != '.' {
            return Err(GremlinParseError::ExpectedDot(i));
        }
        let open_paren = tail_chars[i..].iter().position(|c| *c == '(');
        let open_paren = match open_paren {
            Some(p) => i + p,
            None => return Err(GremlinParseError::UnterminatedStep),
        };
        let close_paren = tail_chars[open_paren..].iter().position(|c| *c == ')');
        let close_paren = match close_paren {
            Some(p) => open_paren + p,
            None => return Err(GremlinParseError::UnterminatedStepArgs),
        };

        let step_name: String = tail_chars[i + 1..open_paren].iter().collect();
        let step_name = step_name.trim();
        let args_raw: String = tail_chars[open_paren + 1..close_paren].iter().collect();
        let args_raw = args_raw.trim();
        let args: Vec<String> = if args_raw.is_empty() {
            Vec::new()
        } else {
            args_raw.split(',').map(|s| s.trim().to_owned()).collect()
        };

        if UNSUPPORTED_STEPS.contains(&step_name) {
            return Err(GremlinParseError::UnsupportedStep(step_name.to_owned()));
        }
        if !SUPPORTED_STEPS.contains(&step_name) {
            return Err(GremlinParseError::UnknownStep(step_name.to_owned()));
        }

        steps.push(GremlinStep {
            step: step_name.to_owned(),
            args,
        });
        i = close_paren + 1;
    }

    if steps.is_empty() {
        return Err(GremlinParseError::NoSteps);
    }

    Ok(GremlinTraversal { start_id, steps })
}

/// Extract the `g.V("id")` start from the remainder after `g.`.
fn regex_captures(rest: &str) -> Option<(String, &str)> {
    let rest = rest.trim_start();
    if !rest.starts_with("V(") {
        return None;
    }
    let after_v = &rest[2..];
    let close = after_v.find(')')?;
    let inner = &after_v[..close];
    let tail = &after_v[close + 1..];
    let start_id = inner.trim();
    let start_id = if (start_id.starts_with('"') && start_id.ends_with('"'))
        || (start_id.starts_with('\'') && start_id.ends_with('\''))
    {
        &start_id[1..start_id.len() - 1]
    } else {
        start_id
    };
    Some((start_id.to_owned(), tail))
}

/// Execute a bounded Gremlin traversal against a [`GraphQuery`].
pub struct GremlinExecutor<'a, Q: GraphQuery> {
    gq: &'a Q,
}

impl<'a, Q: GraphQuery> GremlinExecutor<'a, Q> {
    pub fn new(gq: &'a Q) -> Self {
        Self { gq }
    }

    pub fn execute(&self, query: &str) -> Result<Vec<String>, GremlinParseError> {
        let tr = parse_gremlin(query)?;
        self.execute_traversal(&tr)
    }

    fn execute_traversal(&self, tr: &GremlinTraversal) -> Result<Vec<String>, GremlinParseError> {
        let mut current_nodes = vec![tr.start_id.clone()];
        let mut current_edges: Vec<String> = Vec::new();

        for step in &tr.steps {
            match step.step.as_str() {
                "outE" | "inE" | "bothE" => {
                    let roles = match step.step.as_str() {
                        "outE" => vec!["src"],
                        "inE" => vec!["tgt"],
                        _ => vec!["src", "tgt"],
                    };
                    let mut found: Vec<String> = Vec::new();
                    for nid in &current_nodes {
                        for eid in self.incident_edges(nid) {
                            if found.contains(&eid) {
                                continue;
                            }
                            for role in &roles {
                                let endpoints = self.gq.endpoint_incidence(
                                    &eid,
                                    Some("node"),
                                    Some(role),
                                    None,
                                );
                                if endpoints.contains(nid) {
                                    found.push(eid.clone());
                                    break;
                                }
                            }
                        }
                    }
                    current_edges = found;
                    current_nodes = Vec::new();
                }
                "out" | "in" | "both" => {
                    if !current_edges.is_empty() {
                        let mut found: Vec<String> = Vec::new();
                        for eid in &current_edges {
                            let srcs =
                                self.gq
                                    .endpoint_incidence(eid, Some("node"), Some("src"), None);
                            let tgts =
                                self.gq
                                    .endpoint_incidence(eid, Some("node"), Some("tgt"), None);
                            match step.step.as_str() {
                                "out" => found.extend(tgts),
                                "in" => found.extend(srcs),
                                "both" => {
                                    found.extend(srcs);
                                    found.extend(tgts);
                                }
                                _ => {}
                            }
                        }
                        current_nodes = dedup(found);
                        current_edges = Vec::new();
                    } else {
                        let mut found: Vec<String> = Vec::new();
                        for nid in &current_nodes {
                            for eid in self.incident_edges(nid) {
                                let srcs = self.gq.endpoint_incidence(
                                    &eid,
                                    Some("node"),
                                    Some("src"),
                                    None,
                                );
                                let tgts = self.gq.endpoint_incidence(
                                    &eid,
                                    Some("node"),
                                    Some("tgt"),
                                    None,
                                );
                                match step.step.as_str() {
                                    "out" => {
                                        if srcs.contains(nid) {
                                            found.extend(tgts);
                                        }
                                    }
                                    "in" => {
                                        if tgts.contains(nid) {
                                            found.extend(srcs);
                                        }
                                    }
                                    "both" => {
                                        found.extend(srcs);
                                        found.extend(tgts);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let start_set: BTreeSet<&str> =
                            current_nodes.iter().map(|s| s.as_str()).collect();
                        found.retain(|nid| !start_set.contains(nid.as_str()));
                        current_nodes = dedup(found);
                        current_edges = Vec::new();
                    }
                }
                _ => return Err(GremlinParseError::UnknownStep(step.step.clone())),
            }
        }

        if !current_edges.is_empty() {
            Ok(current_edges)
        } else {
            Ok(current_nodes)
        }
    }

    fn incident_edges(&self, node_id: &str) -> Vec<String> {
        let nb = self.gq.neighbors(node_id, None, false);
        nb.edges
    }
}

fn dedup<T: Ord + Clone>(mut v: Vec<T>) -> Vec<T> {
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockGraph {
        edges: Vec<(String, Vec<String>, Vec<String>)>,
        adjacency: std::collections::HashMap<String, Vec<String>>,
    }

    impl MockGraph {
        fn new() -> Self {
            let mut m = Self {
                edges: Vec::new(),
                adjacency: std::collections::HashMap::new(),
            };
            m.add_edge(
                "test-edge-1",
                vec!["src-node-1".to_owned(), "src-node-2".to_owned()],
                vec!["tgt-node-1".to_owned()],
            );
            m
        }

        fn add_edge(&mut self, edge_id: &str, src_nodes: Vec<String>, tgt_nodes: Vec<String>) {
            self.edges
                .push((edge_id.to_owned(), src_nodes.clone(), tgt_nodes.clone()));
            for src in &src_nodes {
                self.adjacency
                    .entry(src.clone())
                    .or_default()
                    .push(edge_id.to_owned());
            }
            for tgt in &tgt_nodes {
                self.adjacency
                    .entry(tgt.clone())
                    .or_default()
                    .push(edge_id.to_owned());
            }
        }
    }

    impl GraphQuery for MockGraph {
        fn endpoint_incidence(
            &self,
            edge_id: &str,
            endpoint_type: Option<&str>,
            role: Option<&str>,
            _doc_id: Option<&str>,
        ) -> Vec<String> {
            let edge = self.edges.iter().find(|e| e.0 == edge_id);
            let Some(edge) = edge else {
                return Vec::new();
            };
            let want_node = endpoint_type.is_none_or(|et| et == "node");
            let want_edge = endpoint_type.is_none_or(|et| et == "edge");
            let want_src = role.is_none_or(|r| r == "src");
            let want_tgt = role.is_none_or(|r| r == "tgt");
            let mut result: Vec<String> = Vec::new();
            if want_node && want_src {
                for id in &edge.1 {
                    result.push(id.clone());
                }
            }
            if want_node && want_tgt {
                for id in &edge.2 {
                    result.push(id.clone());
                }
            }
            if want_edge && want_src {
                result.push(edge_id.to_owned());
            }
            if want_edge && want_tgt {
                result.push(edge_id.to_owned());
            }
            result.sort();
            result.dedup();
            result
        }

        fn neighbors(
            &self,
            node_id: &str,
            _doc_id: Option<&str>,
            _allow_jump_edge: bool,
        ) -> crate::graph::GraphNeighbors {
            let edges = self.adjacency.get(node_id).cloned().unwrap_or_default();
            let mut nodes: Vec<String> = Vec::new();
            for (eid, srcs, tgts) in &self.edges {
                if eid == node_id {
                    nodes.extend(srcs.clone());
                    nodes.extend(tgts.clone());
                }
            }
            nodes.sort();
            nodes.dedup();
            crate::graph::GraphNeighbors { nodes, edges }
        }
    }

    #[test]
    fn parse_out_e_step() {
        let tr = parse_gremlin(r#"g.V("src-node-1").outE()"#).unwrap();
        assert_eq!(tr.start_id, "src-node-1");
        assert_eq!(tr.steps.len(), 1);
        assert_eq!(tr.steps[0].step, "outE");
    }

    #[test]
    fn parse_in_e_step() {
        let tr = parse_gremlin(r#"g.V("tgt-node-1").inE()"#).unwrap();
        assert_eq!(tr.start_id, "tgt-node-1");
        assert_eq!(tr.steps[0].step, "inE");
    }

    #[test]
    fn parse_out_step() {
        let tr = parse_gremlin(r#"g.V("src-node-1").out()"#).unwrap();
        assert_eq!(tr.steps[0].step, "out");
    }

    #[test]
    fn parse_in_step() {
        let tr = parse_gremlin(r#"g.V("tgt-node-1").in()"#).unwrap();
        assert_eq!(tr.steps[0].step, "in");
    }

    #[test]
    fn parse_both_e_and_both() {
        let tr = parse_gremlin(r#"g.V("src-node-1").bothE().both()"#).unwrap();
        assert_eq!(tr.steps[0].step, "bothE");
        assert_eq!(tr.steps[1].step, "both");
    }

    #[test]
    fn parse_unsupported_repeat() {
        assert!(parse_gremlin(r#"g.V("src-node-1").repeat()"#).is_err());
    }

    #[test]
    fn parse_unsupported_times() {
        assert!(parse_gremlin(r#"g.V("src-node-1").times(2).out()"#).is_err());
    }

    #[test]
    fn parse_unsupported_until() {
        assert!(parse_gremlin(r#"g.V("src-node-1").out().until()"#).is_err());
    }

    #[test]
    fn parse_unknown_step() {
        assert!(parse_gremlin(r#"g.V("src-node-1").drop()"#).is_err());
    }

    #[test]
    fn parse_no_start() {
        assert!(parse_gremlin("g.outE()").is_err());
    }

    #[test]
    fn parse_empty_query() {
        assert!(parse_gremlin("").is_err());
    }

    #[test]
    fn execute_out_e_from_src() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("src-node-1").outE()"#).unwrap();
        assert_eq!(result, vec!["test-edge-1".to_owned()]);
    }

    #[test]
    fn execute_in_e_from_tgt() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("tgt-node-1").inE()"#).unwrap();
        assert_eq!(result, vec!["test-edge-1".to_owned()]);
    }

    #[test]
    fn execute_both_e_from_src() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("src-node-1").bothE()"#).unwrap();
        assert_eq!(result, vec!["test-edge-1".to_owned()]);
    }

    #[test]
    fn execute_out_from_src() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("src-node-1").out()"#).unwrap();
        assert_eq!(result, vec!["tgt-node-1".to_owned()]);
    }

    #[test]
    fn execute_in_from_tgt() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("tgt-node-1").in()"#).unwrap();
        let mut r = result;
        r.sort();
        assert_eq!(r, vec!["src-node-1".to_owned(), "src-node-2".to_owned()]);
    }

    #[test]
    fn execute_both_from_tgt() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("tgt-node-1").both()"#).unwrap();
        let mut r = result;
        r.sort();
        assert_eq!(r, vec!["src-node-1".to_owned(), "src-node-2".to_owned()]);
    }

    #[test]
    fn execute_out_from_tgt_empty() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("tgt-node-1").out()"#).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn execute_in_from_src_empty() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("src-node-1").in()"#).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn execute_missing_vertex() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        let result = exec.execute(r#"g.V("nonexistent-node").outE()"#).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn execute_fail_closed_repeat() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        assert!(exec.execute(r#"g.V("src-node-1").repeat().out()"#).is_err());
    }

    #[test]
    fn execute_fail_closed_drop() {
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);
        assert!(exec.execute(r#"g.V("src-node-1").drop()"#).is_err());
    }

    #[test]
    fn cross_facade_gremlin_core_parity() {
        // Cross-facade parity: core GraphQuery == Gremlin executor
        let gq = MockGraph::new();
        let exec = GremlinExecutor::new(&gq);

        // Core: endpoint_incidence for test-edge-1 src nodes
        let core_src = gq.endpoint_incidence("test-edge-1", Some("node"), Some("src"), None);
        assert_eq!(
            core_src,
            vec!["src-node-1".to_owned(), "src-node-2".to_owned()]
        );

        // Core: endpoint_incidence for test-edge-1 tgt nodes
        let core_tgt = gq.endpoint_incidence("test-edge-1", Some("node"), Some("tgt"), None);
        assert_eq!(core_tgt, vec!["tgt-node-1".to_owned()]);

        // Gremlin outE from src-node-1 -> incident edges where src-node-1 is source
        let gremlin_out_e = exec.execute(r#"g.V("src-node-1").outE()"#).unwrap();
        assert_eq!(gremlin_out_e, vec!["test-edge-1".to_owned()]);

        // Gremlin inE from tgt-node-1 -> incident edges where tgt-node-1 is target
        let gremlin_in_e = exec.execute(r#"g.V("tgt-node-1").inE()"#).unwrap();
        assert_eq!(gremlin_in_e, vec!["test-edge-1".to_owned()]);

        // Gremlin out from src-node-1 -> target nodes
        let gremlin_out = exec.execute(r#"g.V("src-node-1").out()"#).unwrap();
        assert_eq!(gremlin_out, vec!["tgt-node-1".to_owned()]);

        // Gremlin in from tgt-node-1 -> source nodes
        let mut gremlin_in = exec.execute(r#"g.V("tgt-node-1").in()"#).unwrap();
        gremlin_in.sort();
        assert_eq!(
            gremlin_in,
            vec!["src-node-1".to_owned(), "src-node-2".to_owned()]
        );
    }
}
