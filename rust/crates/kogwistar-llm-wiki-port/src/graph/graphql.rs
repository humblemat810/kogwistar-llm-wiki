//! GraphQL schema adapter over the graph query surface.
//! Mirrors Python `src/graphql_schema.py`.
//! PYTHON_PARITY_V1: rust=rust/crates/kogwistar-llm-wiki-port/src/graph/graphql.rs; python=src/graphql_schema.py

use crate::graph::GraphQuery;

/// Wraps a [`GraphQuery`] with GraphQL-style query exposure.
///
/// This is the data-access layer that a GraphQL server (e.g. async-graphql,
/// juniper) would call from its resolvers. It mirrors the Python
/// `GraphQLSchemaAdapter`, which delegates through `ScopeAdapter` to
/// `GraphQuery.endpoint_incidence()`.
pub struct GraphqlSchemaAdapter<'a, Q: GraphQuery> {
    adapter: &'a Q,
}

impl<'a, Q: GraphQuery> GraphqlSchemaAdapter<'a, Q> {
    pub fn new(graph_query: &'a Q) -> Self {
        Self {
            adapter: graph_query,
        }
    }

    pub fn inner(&self) -> &'a Q {
        self.adapter
    }

    /// Resolve endpoint IDs for an edge (Gremlin outE/inE/bothE equivalent).
    pub fn endpoint_incidence(
        &self,
        edge_id: &str,
        endpoint_type: Option<&str>,
        role: Option<&str>,
        doc_id: Option<&str>,
    ) -> Vec<String> {
        self.adapter
            .endpoint_incidence(edge_id, endpoint_type, role, doc_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::GraphNeighbors;

    struct MockGraph;

    impl GraphQuery for MockGraph {
        fn endpoint_incidence(
            &self,
            edge_id: &str,
            endpoint_type: Option<&str>,
            role: Option<&str>,
            _doc_id: Option<&str>,
        ) -> Vec<String> {
            if edge_id == "test-edge-1" {
                match (endpoint_type, role) {
                    (Some("node"), Some("src")) => {
                        vec!["src-node-1".to_owned(), "src-node-2".to_owned()]
                    }
                    (Some("node"), Some("tgt")) => vec!["tgt-node-1".to_owned()],
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            }
        }

        fn neighbors(
            &self,
            _node_id: &str,
            _doc_id: Option<&str>,
            _allow_jump_edge: bool,
        ) -> GraphNeighbors {
            GraphNeighbors::default()
        }
    }

    #[test]
    fn adapter_wraps_graph_query() {
        let gq = MockGraph;
        let adapter = GraphqlSchemaAdapter::new(&gq);
        assert!(std::ptr::eq(adapter.inner(), &gq));
    }

    #[test]
    fn endpoint_incidence_delegates_src() {
        let gq = MockGraph;
        let adapter = GraphqlSchemaAdapter::new(&gq);
        let result = adapter.endpoint_incidence("test-edge-1", Some("node"), Some("src"), None);
        assert_eq!(
            result,
            vec!["src-node-1".to_owned(), "src-node-2".to_owned()]
        );
    }

    #[test]
    fn endpoint_incidence_delegates_tgt() {
        let gq = MockGraph;
        let adapter = GraphqlSchemaAdapter::new(&gq);
        let result = adapter.endpoint_incidence("test-edge-1", Some("node"), Some("tgt"), None);
        assert_eq!(result, vec!["tgt-node-1".to_owned()]);
    }
}
