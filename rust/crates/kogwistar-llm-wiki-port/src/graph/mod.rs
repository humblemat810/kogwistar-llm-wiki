//! Graph query facade over the Rust port's graph store.
//! Mirrors Python `kogwistar.graph_query` and `kogwistar.server.auth_middleware` ScopeAdapter surface.
//! PYTHON_PARITY_V1: rust=rust/crates/kogwistar-llm-wiki-port/src/graph/; python=src/scope_adapter.py, src/graphql_schema.py, src/gremlin_parser.py

/// Result of a neighbors query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphNeighbors {
    pub nodes: Vec<String>,
    pub edges: Vec<String>,
}

/// Trait mirroring Python `GraphQuery` read surface.
///
/// Implementations are storage-neutral: they receive already scope-filtered
/// records and project endpoint rows. Tombstoned rows are excluded so a stale
/// projection cannot reintroduce a deleted relationship.
pub trait GraphQuery {
    /// Return directed endpoint IDs for an edge, filtered by endpoint type and role.
    ///
    /// Direction is encoded by `role` ("src"/"tgt"); hyperedge attachment is
    /// encoded by `endpoint_type` ("node"/"edge").
    fn endpoint_incidence(
        &self,
        edge_id: &str,
        endpoint_type: Option<&str>,
        role: Option<&str>,
        doc_id: Option<&str>,
    ) -> Vec<String>;

    /// Return incident nodes/edges for a node id.
    fn neighbors(
        &self,
        node_id: &str,
        doc_id: Option<&str>,
        allow_jump_edge: bool,
    ) -> GraphNeighbors;
}

pub mod graphql;
pub mod gremlin;
