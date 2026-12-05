//! Target-agnostic audit scenarios.
//!
//! Every function in this module is pure Rust over the shared kogwistar
//! domain crates. The native parity test and the browser WASM export call the
//! same functions with the same fixtures, so a difference between the two
//! runs is a real semantic difference and not a harness artefact.
//!
//! Nothing in this module re-implements graph, identity, lifecycle,
//! provenance, ACL, event, transaction or vector semantics. It only calls the
//! shared crates and reports what they returned.

use kogwistar_contracts::{canonical_json, stable_id, stable_id_from_json};
use kogwistar_engine::EntityProjection;
use kogwistar_store::{
    resolve_graph_edge_redirect_id, resolve_graph_node_as_of_id, resolve_graph_node_redirect_id,
    DistanceMetric, EntityEvent, GraphRecord, GraphScope, MetadataFilter, VectorQuery,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// A cloneable handle over one shared kogwistar transport.
///
/// The native socket transport is not `Clone`, so the agent runtime cannot
/// hold it directly. This wrapper only forwards the two transport calls; it
/// adds no graph, identity, transaction or vector semantics. It exists so the
/// same agent harness code can run over the native socket transport and over
/// the browser wasm-bindgen transport.
#[derive(Debug)]
pub struct SharedTransport<T: kogwistar_store_pglite::transport::PgliteTransport + 'static>(
    std::sync::Arc<T>,
);

impl<T: kogwistar_store_pglite::transport::PgliteTransport + 'static> Clone for SharedTransport<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: kogwistar_store_pglite::transport::PgliteTransport + 'static> SharedTransport<T> {
    /// Wrap one transport in a cloneable handle.
    pub fn new(transport: T) -> Self {
        Self(std::sync::Arc::new(transport))
    }
}

impl<T: kogwistar_store_pglite::transport::PgliteTransport + 'static>
    kogwistar_store_pglite::transport::PgliteTransport for SharedTransport<T>
{
    async fn query(
        &self,
        statement: &kogwistar_store_pglite::Statement,
    ) -> Result<Vec<serde_json::Map<String, Value>>, kogwistar_store_pglite::PgliteSqlError> {
        self.0.query(statement).await
    }

    async fn exec(&self, sql: &str) -> Result<(), kogwistar_store_pglite::PgliteSqlError> {
        self.0.exec(sql).await
    }
}

/// Render a graph record as JSON without requiring a serde derive on the
/// shared store model.
pub fn record_json(record: &GraphRecord) -> Value {
    json!({
        "id": record.id,
        "document": record.document,
        "metadata": Value::Object(record.metadata.clone()),
        "embedding": record.embedding,
    })
}

/// Render a vector match as JSON without requiring a serde derive on the
/// shared store model.
pub fn match_json(found: &kogwistar_store::VectorMatch) -> Value {
    json!({
        "record": record_json(&found.record),
        "distance": found.distance,
    })
}

/// The namespace every audit scenario writes into.
pub const AUDIT_NAMESPACE: &str = "wasm-audit";

/// Build the shared audit scope.
pub fn audit_scope() -> GraphScope {
    GraphScope {
        namespace: AUDIT_NAMESPACE.to_owned(),
        workspace_id: None,
        graph_space: None,
    }
}

/// A helper that records a check outcome without deciding pass or fail.
pub fn check(name: &str, ok: bool, detail: Value) -> Map<String, Value> {
    let mut entry = Map::new();
    entry.insert("name".to_owned(), Value::String(name.to_owned()));
    entry.insert("ok".to_owned(), Value::Bool(ok));
    entry.insert("detail".to_owned(), detail);
    entry
}

/// Scenario A: canonical identity and serialization.
///
/// Exercises `canonical_json`, `stable_id`, `stable_id_from_json` and the
/// canonical entity-event envelope from `kogwistar-contracts`.
pub fn contracts_scenario() -> Value {
    let mut checks = Vec::new();

    let payload = json!({"b": 2, "a": 1});
    let canonical = canonical_json(&payload, false);
    checks.push(check(
        "canonical_json sorts keys and is stable",
        canonical == "{\"a\":1,\"b\":2}",
        json!({ "canonical": canonical }),
    ));

    let id_one = stable_id("node", &["alpha".to_owned(), "beta".to_owned()]);
    let id_two = stable_id("node", &["alpha".to_owned(), "beta".to_owned()]);
    let id_other = stable_id("node", &["beta".to_owned(), "alpha".to_owned()]);
    checks.push(check(
        "stable_id is deterministic for the same kind and parts",
        id_one == id_two,
        json!({ "id": id_one.to_string() }),
    ));
    checks.push(check(
        "stable_id depends on the ordered parts",
        id_one != id_other,
        json!({ "reordered": id_other.to_string() }),
    ));

    let from_json = stable_id_from_json(r#"["node","alpha","beta"]"#).expect("stable id from json");
    checks.push(check(
        "stable_id_from_json agrees with stable_id over the same values",
        from_json == id_one,
        json!({ "id": from_json.to_string() }),
    ));

    json!({ "scenario": "contracts", "checks": checks })
}

/// Scenario B: event replay, ordering, supersession and tombstones.
///
/// Uses the shared golden fixture `contracts/golden/event-replay.json` and the
/// shared `EntityProjection` reducer from `kogwistar-engine`.
pub fn event_replay_scenario(fixture: &Value) -> Value {
    let mut checks = Vec::new();
    let namespace = fixture["namespace"].as_str().unwrap_or("ns");
    let mut projection = EntityProjection::empty();
    let mut replay_error: Option<String> = None;
    let mut replacement_summary: Option<String> = None;

    for envelope in fixture["events"].as_array().into_iter().flatten() {
        let entity = &envelope["entity"];
        let seq = envelope["event_seq"].as_i64().unwrap_or_default();
        let event_type = envelope["type"].as_str().unwrap_or_default();
        let op = match event_type {
            "entity.upsert" => "UPSERT",
            "entity.tombstone" | "entity.delete" | "entity.remove" => "TOMBSTONE",
            other => {
                replay_error = Some(format!("unsupported fixture event type: {other}"));
                break;
            }
        };
        let event = EntityEvent {
            namespace: namespace.to_owned(),
            seq,
            event_id: format!("shared-fixture-{seq}"),
            entity_kind: entity["type"].as_str().unwrap_or("entity").to_owned(),
            entity_id: entity["id"].as_str().unwrap_or_default().to_owned(),
            op: op.to_owned(),
            payload: json!({ "entity": entity.clone() }),
        };
        if let Err(error) = projection.fold(&event) {
            replay_error = Some(error.to_string());
            break;
        }
        if seq
            == fixture["expected_replay"]["replacement_is_observable_at_sequence"]
                .as_i64()
                .unwrap_or_default()
        {
            replacement_summary = projection.payload()["entities"][r#"["entity","node:alpha"]"#]
                ["entity"]["summary"]
                .as_str()
                .map(str::to_owned);
        }
    }

    checks.push(check(
        "the shared replay fixture folds without error",
        replay_error.is_none(),
        json!({ "error": replay_error }),
    ));

    let payload = projection.payload();
    let entities = payload["entities"].as_object().cloned().unwrap_or_default();
    let mut active: Vec<String> = entities
        .values()
        .filter(|value| value["deleted"] == false)
        .filter_map(|value| value["entity_id"].as_str().map(str::to_owned))
        .collect();
    active.sort_unstable();
    let mut tombstoned: Vec<String> = entities
        .values()
        .filter(|value| value["deleted"] == true)
        .filter_map(|value| value["entity_id"].as_str().map(str::to_owned))
        .collect();
    tombstoned.sort_unstable();

    checks.push(check(
        "the replay cursor matches the shared fixture",
        projection.last_seq()
            == fixture["expected_replay"]["cursor"]
                .as_i64()
                .unwrap_or_default(),
        json!({ "last_seq": projection.last_seq() }),
    ));
    checks.push(check(
        "the active entities match the shared fixture",
        Value::Array(active.iter().map(|id| Value::String(id.clone())).collect())
            == fixture["expected_replay"]["active_entities"],
        json!({ "active": active }),
    ));
    checks.push(check(
        "the tombstoned entities match the shared fixture",
        Value::Array(
            tombstoned
                .iter()
                .map(|id| Value::String(id.clone()))
                .collect(),
        ) == fixture["expected_replay"]["tombstoned_entities"],
        json!({ "tombstoned": tombstoned }),
    ));
    checks.push(check(
        "a replacement is observable at the shared sequence",
        replacement_summary.as_deref() == Some("replacement"),
        json!({ "summary": replacement_summary }),
    ));

    json!({ "scenario": "event_replay", "checks": checks })
}

/// Scenario C: delegation authority, capability attenuation and bounded output.
///
/// Uses the shared golden fixture `contracts/golden/delegation-authority-v1.json`
/// plus the shared `kogwistar-contracts::delegation` and `kogwistar-agent`
/// delegation helpers.
pub fn delegation_scenario(fixture: &Value) -> Value {
    use kogwistar_agent::{bounded_child_result, delegated_initial_state, DelegationSpec};
    use kogwistar_contracts::{attenuate_capabilities, DelegationAuthorityV1};

    let mut checks = Vec::new();

    let parent: BTreeSet<String> = fixture["effective_capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect();
    let authority = DelegationAuthorityV1::new(
        fixture["delegated_by"].as_str().unwrap_or("agent:parent"),
        &parent,
    )
    .expect("delegation authority");
    checks.push(check(
        "the shared authority fixture round-trips",
        authority.schema_version == fixture["schema_version"].as_u64().unwrap_or_default() as u32
            && authority.delegated_by == fixture["delegated_by"]
            && Value::Array(
                authority
                    .effective_capabilities
                    .iter()
                    .map(|item| Value::String(item.clone()))
                    .collect(),
            ) == fixture["effective_capabilities"],
        json!({ "authority": serde_json::to_value(&authority).unwrap_or(Value::Null) }),
    ));

    let narrowed =
        attenuate_capabilities(&parent, Some(&BTreeSet::from(["graph.read".to_owned()])))
            .expect("attenuation");
    checks.push(check(
        "attenuation accepts a narrower capability set",
        narrowed == BTreeSet::from(["graph.read".to_owned()]),
        json!({ "narrowed": narrowed.iter().collect::<Vec<_>>() }),
    ));

    let widened = BTreeSet::from(["service.manage".to_owned()]);
    let expansion = attenuate_capabilities(&parent, Some(&widened));
    checks.push(check(
        "attenuation rejects a capability expansion",
        expansion.is_err(),
        json!({ "error": expansion.err().map(|error| error.to_string()) }),
    ));

    let mut parent_state = Map::new();
    parent_state.insert(
        "effective_capabilities".to_owned(),
        Value::Array(
            parent
                .iter()
                .map(|item| Value::String(item.clone()))
                .collect(),
        ),
    );
    parent_state.insert("workspace".to_owned(), Value::String("audit-ws".to_owned()));
    parent_state.insert("_private".to_owned(), Value::String("hidden".to_owned()));

    let spec = DelegationSpec {
        model_profile: "audit-profile".to_owned(),
        requested_capabilities: vec!["graph.read".to_owned()],
        context_keys: vec!["workspace".to_owned(), "_private".to_owned()],
        max_output_bytes: 64,
        max_steps: Some(4),
        max_model_calls: None,
        max_tokens: None,
        max_cost: None,
    };
    let child_state = delegated_initial_state(&parent_state, &spec).expect("child state");
    checks.push(check(
        "the child state carries the attenuated capabilities",
        child_state["effective_capabilities"] == json!(["graph.read"]),
        json!({ "child": Value::Object(child_state.clone()) }),
    ));
    checks.push(check(
        "the child state inherits only the requested context keys",
        child_state["workspace"] == json!("audit-ws") && child_state.get("_private").is_none(),
        json!({ "workspace": child_state.get("workspace") }),
    ));
    checks.push(check(
        "the child state carries the step budget",
        child_state["step_budget"] == json!(4),
        json!({ "step_budget": child_state.get("step_budget") }),
    ));

    let oversized = json!({ "payload": "x".repeat(200) });
    let bounded = bounded_child_result(&oversized, 64).expect("bounded result");
    checks.push(check(
        "an oversized child result is truncated with its digest",
        bounded["truncated"] == json!(true)
            && bounded["result"] == Value::Null
            && bounded["digest"]
                .as_str()
                .is_some_and(|digest| !digest.is_empty()),
        json!({ "bounded": Value::Object(bounded) }),
    ));

    json!({ "scenario": "delegation", "checks": checks })
}

/// Scenario D: revision, supersession, redirect and as-of resolution.
///
/// Uses the shared `kogwistar-store` traversal helpers over synthetic records
/// that carry the same lifecycle metadata the stores write.
pub fn revision_scenario() -> Value {
    let mut checks = Vec::new();

    let node = |id: &str, metadata: Value| GraphRecord {
        id: id.to_owned(),
        document: Some(json!({ "id": id }).to_string()),
        metadata: metadata.as_object().cloned().unwrap_or_default(),
        embedding: None,
    };

    let nodes = vec![
        node(
            "node-old",
            json!({
                "redirect_to_id": "node-new",
                "lifecycle_status": "active",
                "effective_from": "2024-01-01T00:00:00+00:00",
                "effective_to": "2024-06-01T00:00:00+00:00",
            }),
        ),
        node(
            "node-new",
            json!({
                "lifecycle_status": "active",
                "effective_from": "2024-06-01T00:00:00+00:00",
            }),
        ),
    ];

    let redirected = resolve_graph_node_redirect_id("node-old", &nodes);
    checks.push(check(
        "a superseded node resolves through its redirect",
        redirected.as_deref() == Some("node-new"),
        json!({ "redirected": redirected }),
    ));

    let as_of_old =
        resolve_graph_node_as_of_id("node-new", &nodes, "2024-03-01T00:00:00+00:00", true, 8);
    checks.push(check(
        "an as-of lookup before the effective window does not resolve the new node",
        as_of_old.is_ok()
            && as_of_old
                .as_ref()
                .ok()
                .and_then(|value| value.as_deref())
                .is_none(),
        json!({ "as_of": as_of_old.as_ref().err().map(|error| error.to_string()) }),
    ));

    let as_of_new =
        resolve_graph_node_as_of_id("node-new", &nodes, "2024-09-01T00:00:00+00:00", true, 8);
    checks.push(check(
        "an as-of lookup inside the effective window resolves the new node",
        as_of_new.as_ref().ok().and_then(|value| value.as_deref()) == Some("node-new"),
        json!({ "as_of": as_of_new.as_ref().err().map(|error| error.to_string()) }),
    ));

    let tombstoned = vec![node(
        "node-dead",
        json!({ "lifecycle_status": "tombstoned" }),
    )];
    let tombstone_redirect = resolve_graph_node_redirect_id("node-dead", &tombstoned);
    checks.push(check(
        "a tombstoned node without a redirect does not resolve elsewhere",
        tombstone_redirect.is_none(),
        json!({ "redirected": tombstone_redirect }),
    ));

    let edges = vec![
        node(
            "edge-old",
            json!({ "redirect_to_id": "edge-new", "lifecycle_status": "active" }),
        ),
        node("edge-new", json!({ "lifecycle_status": "active" })),
    ];
    let edge_redirect = resolve_graph_edge_redirect_id("edge-old", &edges);
    checks.push(check(
        "a superseded edge resolves through its redirect",
        edge_redirect.as_deref() == Some("edge-new"),
        json!({ "redirected": edge_redirect }),
    ));

    json!({ "scenario": "revision", "checks": checks })
}

/// Scenario E: the in-memory store's graph, event and vector contracts.
///
/// Exercises `kogwistar-store-memory` end to end: write a graph record, read
/// it back, run a vector query, append an event and observe the projection.
pub async fn memory_store_scenario() -> Value {
    use kogwistar_store::{
        EventReadStore, EventWriteStore, GraphReadStore, GraphWriteStore, NewEntityEvent,
        VectorCollectionStore,
    };
    use kogwistar_store_memory::InMemoryStore;

    let mut checks = Vec::new();
    let store = InMemoryStore::default();
    let namespace = AUDIT_NAMESPACE.to_owned();

    let mut metadata = Map::new();
    metadata.insert("namespace".to_owned(), Value::String(namespace.clone()));
    metadata.insert(
        "lifecycle_status".to_owned(),
        Value::String("active".to_owned()),
    );
    metadata.insert(
        "provenance".to_owned(),
        json!({ "source_uri": "urn:audit", "source_document_id": "audit-doc" }),
    );
    let record = GraphRecord {
        id: "memory-node".to_owned(),
        document: Some(json!({ "id": "memory-node" }).to_string()),
        metadata,
        embedding: Some(vec![1.0, 0.0, 0.0]),
    };

    let written = store.upsert_graph_record(&namespace, record.clone()).await;
    checks.push(check(
        "the memory store accepts a graph record",
        written.is_ok(),
        json!({ "error": written.err().map(|error| error.to_string()) }),
    ));

    let read = store.graph_record(&namespace, "memory-node").await;
    checks.push(check(
        "the memory store returns the graph record",
        read.as_ref()
            .ok()
            .and_then(|value| value.as_ref())
            .is_some_and(|found| found.id == "memory-node"),
        json!({ "record": read.ok().flatten().map(|found| record_json(&found)) }),
    ));

    let query = VectorQuery {
        embedding: vec![1.0, 0.0, 0.0],
        limit: 5,
        metadata: MetadataFilter::default(),
        metric: DistanceMetric::Cosine,
    };
    let matches = store.vector_query(&namespace, &query).await;
    checks.push(check(
        "the memory store returns the vector match",
        matches
            .as_ref()
            .ok()
            .is_some_and(|rows| rows.iter().any(|row| row.record.id == "memory-node")),
        json!({ "matches": matches.ok().map(|rows| Value::Array(rows.iter().map(match_json).collect())) }),
    ));

    let event = NewEntityEvent {
        event_id: "audit-event-1".to_owned(),
        entity_kind: "node".to_owned(),
        entity_id: "memory-node".to_owned(),
        op: "UPSERT".to_owned(),
        payload: json!({ "entity": { "id": "memory-node", "type": "node" } }),
    };
    let appended = store.append_entity_event(&namespace, event).await;
    checks.push(check(
        "the memory store appends an entity event",
        appended.is_ok(),
        json!({ "error": appended.err().map(|error| error.to_string()) }),
    ));

    let events = store.replay_events(&namespace, 0, 10).await;
    checks.push(check(
        "the memory store reads the event back in order",
        events.as_ref().ok().is_some_and(|rows| {
            rows.first()
                .is_some_and(|row| row.event_id == "audit-event-1")
        }),
        json!({ "events": events.ok().map(|rows| rows.len()) }),
    ));

    let collection = store
        .upsert_vector_collection(&namespace, "audit-index", vec![record.clone()])
        .await;
    checks.push(check(
        "the memory store upserts a vector collection",
        collection.is_ok(),
        json!({ "error": collection.err().map(|error| error.to_string()) }),
    ));

    json!({ "scenario": "memory_store", "checks": checks })
}

/// Build a graph record with the shared scope metadata and an optional embedding.
pub fn audit_record(id: &str, embedding: Option<Vec<f32>>) -> GraphRecord {
    let scope = audit_scope();
    let mut metadata = Map::new();
    metadata.insert(
        "namespace".to_owned(),
        Value::String(scope.namespace.clone()),
    );
    metadata.insert(
        "lifecycle_status".to_owned(),
        Value::String("active".to_owned()),
    );
    metadata.insert(
        "provenance".to_owned(),
        json!({ "source_uri": "urn:audit", "source_document_id": "audit-document" }),
    );
    metadata.insert("entity_revision".to_owned(), Value::from(1));
    GraphRecord {
        id: id.to_owned(),
        document: Some(json!({ "id": id }).to_string()),
        metadata,
        embedding,
    }
}

/// Build a new entity event for the audit namespace.
pub fn audit_event(event_id: &str, entity_id: &str, op: &str) -> kogwistar_store::NewEntityEvent {
    kogwistar_store::NewEntityEvent {
        event_id: event_id.to_owned(),
        entity_kind: "node".to_owned(),
        entity_id: entity_id.to_owned(),
        op: op.to_owned(),
        payload: json!({ "entity": { "id": entity_id, "type": "node" } }),
    }
}

/// Read one graph projection record back through the shared SQL contract.
pub async fn read_record<T: kogwistar_store_pglite::transport::PgliteTransport>(
    store: &kogwistar_store_pglite::store::PgliteStore<T>,
    id: &str,
) -> Option<GraphRecord> {
    use kogwistar_store::GraphProjectionRead;
    let scope = audit_scope();
    let read = GraphProjectionRead {
        scope: scope.clone(),
        table: "gke_nodes".to_owned(),
        ids: Some(vec![id.to_owned()]),
        metadata: MetadataFilter::default(),
        limit: 10,
    };
    let statement =
        kogwistar_store_pglite::graph_projection_records_statement(&store.tables().schema, &read)
            .ok()?;
    let rows = store.transport().query(&statement).await.ok()?;
    rows.first()
        .and_then(|row| kogwistar_store_pglite::graph_record_from_row(row).ok())
}

/// Write one graph projection row through the shared statement builder.
///
/// The builder takes the pgvector flag explicitly, so the write matches the
/// pgvector-free schema that `PgliteStore::ensure_schema` creates on every
/// platform. This is the same call the core browser proof uses.
pub async fn upsert_projection_via_shared_sql<
    T: kogwistar_store_pglite::transport::PgliteTransport,
>(
    store: &kogwistar_store_pglite::store::PgliteStore<T>,
    record: &GraphRecord,
) -> Result<(), String> {
    let statement = kogwistar_store_pglite::upsert_graph_projection_statement(
        &store.tables().schema,
        "gke_nodes",
        record,
        3,
        false,
    )
    .map_err(|error| error.to_string())?;
    store
        .transport()
        .query(&statement)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Scenario F: the PGlite transaction, atomicity, revision and tombstone contracts.
///
/// This runs over the shared `PgliteStore`, so the same scenario runs against
/// the native socket transport and against the browser wasm-bindgen transport.
pub async fn pglite_scenario<T: kogwistar_store_pglite::transport::PgliteTransport>(
    schema: &str,
    transport: T,
) -> Value {
    use kogwistar_store::{EventReadStore, EventWriteStore, GraphProjectionWriteStore, StoreError};
    use kogwistar_store_pglite::store::PgliteStore;

    let mut checks = Vec::new();
    let namespace = AUDIT_NAMESPACE.to_owned();
    let store = match PgliteStore::new(schema, transport) {
        Ok(store) => store,
        Err(error) => {
            return json!({
                "scenario": "pglite",
                "checks": [check("the PGlite store is constructed", false, json!({ "error": error.to_string() }))],
            });
        }
    };

    let schema_result = store.ensure_schema(3).await;
    checks.push(check(
        "the shared graph schema is created",
        schema_result.is_ok(),
        json!({ "error": schema_result.err().map(|error| error.to_string()) }),
    ));

    // 1. A committed group writes the node, the event and the embedding.
    let commit = store
        .in_transaction(|store| {
            let namespace = namespace.clone();
            Box::pin(async move {
                upsert_projection_via_shared_sql(
                    store,
                    &audit_record("audit-node", Some(vec![1.0, 0.0, 0.0])),
                )
                .await
                .map_err(|message| StoreError::Backend {
                    backend: "audit".to_owned(),
                    message,
                })?;
                upsert_projection_via_shared_sql(
                    store,
                    &audit_record("audit-durable-node", Some(vec![0.5, 0.5, 0.0])),
                )
                .await
                .map_err(|message| StoreError::Backend {
                    backend: "audit".to_owned(),
                    message,
                })?;
                store
                    .append_entity_event(
                        &namespace,
                        audit_event("audit-event-commit", "audit-node", "UPSERT"),
                    )
                    .await?;
                Ok(())
            })
        })
        .await;
    checks.push(check(
        "the committed group succeeds",
        commit.is_ok(),
        json!({ "error": commit.err().map(|error| error.to_string()) }),
    ));

    let committed = read_record(&store, "audit-node").await;
    checks.push(check(
        "the committed node carries its embedding and provenance",
        committed.as_ref().is_some_and(|record| {
            record.embedding == Some(vec![1.0, 0.0, 0.0])
                && record.metadata.get("provenance").is_some()
                && record
                    .metadata
                    .get("lifecycle_status")
                    .and_then(Value::as_str)
                    == Some("active")
        }),
        json!({ "record": committed.as_ref().map(record_json) }),
    ));

    let seq = store.latest_event_seq(&namespace).await;
    checks.push(check(
        "the committed event advanced the sequence",
        seq.as_ref().ok().is_some_and(|value| *value >= 1),
        json!({ "seq": seq.clone().ok() }),
    ));

    // 2. A rolled back group leaves no partial write.
    let rollback = store
        .in_transaction(|store| {
            let namespace = namespace.clone();
            Box::pin(async move {
                upsert_projection_via_shared_sql(
                    store,
                    &audit_record("audit-node-rolled-back", Some(vec![0.0, 1.0, 0.0])),
                )
                .await
                .map_err(|message| StoreError::Backend {
                    backend: "audit".to_owned(),
                    message,
                })?;
                store
                    .append_entity_event(
                        &namespace,
                        audit_event("audit-event-rollback", "audit-node-rolled-back", "UPSERT"),
                    )
                    .await?;
                Err::<(), _>(StoreError::Backend {
                    backend: "audit".to_owned(),
                    message: "the group fails on purpose".to_owned(),
                })
            })
        })
        .await;
    checks.push(check(
        "the failing group reports its error",
        rollback.is_err(),
        json!({ "error": rollback.err().map(|error| error.to_string()) }),
    ));

    let rolled_back = read_record(&store, "audit-node-rolled-back").await;
    checks.push(check(
        "the rolled back node is not visible",
        rolled_back.is_none(),
        json!({ "record": rolled_back.as_ref().map(record_json) }),
    ));

    let seq_after_rollback = store.latest_event_seq(&namespace).await;
    checks.push(check(
        "the rolled back event did not advance the sequence",
        seq_after_rollback == seq,
        json!({ "before": seq.clone().ok(), "after": seq_after_rollback.clone().ok() }),
    ));

    // 3. A second revision of the same identity supersedes the first one.
    let mut second_revision = audit_record("audit-node", Some(vec![0.0, 0.0, 1.0]));
    second_revision
        .metadata
        .insert("entity_revision".to_owned(), Value::from(2));
    let revision = upsert_projection_via_shared_sql(&store, &second_revision).await;
    checks.push(check(
        "a second revision of the same identity is accepted",
        revision.is_ok(),
        json!({ "error": revision.clone().err() }),
    ));

    let superseded = read_record(&store, "audit-node").await;
    checks.push(check(
        "the second revision replaces the first one",
        superseded.as_ref().is_some_and(|record| {
            record.embedding == Some(vec![0.0, 0.0, 1.0])
                && record
                    .metadata
                    .get("entity_revision")
                    .and_then(Value::as_i64)
                    == Some(2)
        }),
        json!({ "record": superseded.as_ref().map(record_json) }),
    ));

    // 4. A tombstone removes the projection row.
    let mut tombstone = audit_record("audit-node", Some(vec![0.0, 0.0, 1.0]));
    tombstone.metadata.insert(
        "lifecycle_status".to_owned(),
        Value::String("tombstoned".to_owned()),
    );
    let tombstone_write = upsert_projection_via_shared_sql(&store, &tombstone).await;
    checks.push(check(
        "a tombstoned revision is accepted",
        tombstone_write.is_ok(),
        json!({ "error": tombstone_write.clone().err() }),
    ));

    let deleted = store
        .delete_graph_projection_record(&namespace, "node", "audit-node")
        .await;
    checks.push(check(
        "the tombstoned projection is deleted",
        deleted.as_ref().ok() == Some(&true),
        json!({ "deleted": deleted.clone().ok() }),
    ));

    let gone = read_record(&store, "audit-node").await;
    checks.push(check(
        "the tombstoned node is no longer visible",
        gone.is_none(),
        json!({ "record": gone.as_ref().map(record_json) }),
    ));

    // 5. A rejected statement propagates the backend error.
    let invalid = store
        .transport()
        .query(&kogwistar_store_pglite::Statement {
            sql: "SELECT * FROM this_table_does_not_exist".to_owned(),
            params: Vec::new(),
        })
        .await;
    checks.push(check(
        "an invalid statement propagates the backend error",
        invalid.is_err(),
        json!({ "error": invalid.err().map(|error| error.to_string()) }),
    ));

    // 6. Observation, not a contract check: a projection record that carries
    //    its own workspace and graph-space scope cannot be deleted by
    //    `delete_graph_projection_record`, because that method builds a
    //    namespace-only scope while the upsert writes the record's own scope.
    //    This is shared Rust behaviour, identical natively and in the browser.
    let mut scoped_record = audit_record("audit-node-scoped", Some(vec![1.0, 0.0, 0.0]));
    scoped_record.metadata.insert(
        "workspace_id".to_owned(),
        Value::String("other-ws".to_owned()),
    );
    scoped_record.metadata.insert(
        "graph_space".to_owned(),
        Value::String("other-space".to_owned()),
    );
    let scoped_write = store
        .upsert_graph_projection_record(&namespace, "node", scoped_record)
        .await;
    let scoped_delete = store
        .delete_graph_projection_record(&namespace, "node", "audit-node-scoped")
        .await;
    let observations = vec![json!({
        "name": "a projection record with its own workspace and graph-space scope is not deletable by the namespace-scoped delete",
        "upsert_accepted": scoped_write.is_ok(),
        "delete_returned": scoped_delete.ok(),
        "classification": "shared-implementation",
        "note": "delete_graph_projection_record matches on a namespace-only scope, so a record whose metadata carries workspace_id or graph_space never matches the delete predicate",
    })];

    // 7. Divergence probe: the `PgliteStore` trait write path hard-codes a
    //    pgvector cast, while `PgliteStore::ensure_schema` creates a
    //    pgvector-free schema. The write therefore only succeeds on a
    //    database that happens to have the pgvector extension installed.
    let trait_write = store
        .upsert_graph_projection_record(
            &namespace,
            "node",
            audit_record("audit-node-trait-path", Some(vec![1.0, 0.0, 0.0])),
        )
        .await;
    let trait_error = trait_write.err().map(|error| error.to_string());

    json!({
        "scenario": "pglite",
        "checks": checks,
        "observations": observations,
        "divergences": [{
            "name": "the PgliteStore trait upsert hard-codes a pgvector cast",
            "trait_write_error": trait_error,
            "classification": "shared-implementation",
            "invariant_violated": "the same store contract must behave identically on native and browser",
            "note": "PgliteStore::ensure_schema calls ensure_graph_schema_sql(..., use_pgvector = false), which creates embedding TEXT, but PgliteStore::upsert_graph_projection_record inlines $4::TEXT::vector instead of using upsert_graph_projection_statement(..., use_pgvector = false). On a server with the pgvector extension the cast resolves and Postgres converts vector to text by I/O, storing the same bytes; on a database without the extension the statement fails with type vector does not exist.",
        }],
    })
}

/// Scenario G: agent orchestration over the shared store.
///
/// This drives the real `kogwistar_agent::AgentHarness` through the real
/// `WorkflowRuntimeLike` contract. The runtime is generic over the shared
/// `PgliteTransport`, so the same harness code runs natively and in the
/// browser. This is the check that the `Send + Sync` agent call chain can
/// reach a browser-hosted database.
pub async fn agent_scenario<
    T: kogwistar_store_pglite::transport::PgliteTransport + Clone + 'static,
>(
    schema: &str,
    transport: T,
) -> Value {
    use kogwistar_agent::{
        AgentHarness, AgentHarnessOptions, AgentInvocationRequest, AgentResumeRequest,
        AgentWorkflowMode, BoxFuture, WorkflowRuntimeLike,
    };
    use kogwistar_store::{EventReadStore, EventWriteStore, NewEntityEvent};
    use kogwistar_store_pglite::store::PgliteStore;
    use std::sync::Arc;

    let mut checks = Vec::new();
    let namespace = AUDIT_NAMESPACE.to_owned();

    /// The workflow runtime the harness drives.
    ///
    /// It holds only the shared transport, which is `Send + Sync`, so the
    /// runtime satisfies the harness's `Send + Sync` contract in the browser
    /// exactly as it does natively.
    struct AuditRuntime<T: kogwistar_store_pglite::transport::PgliteTransport + Clone + 'static> {
        transport: T,
        schema: String,
        namespace: String,
    }

    impl<T: kogwistar_store_pglite::transport::PgliteTransport + Clone + 'static>
        WorkflowRuntimeLike for AuditRuntime<T>
    {
        fn run<'a>(
            &'a self,
            request: AgentInvocationRequest,
        ) -> BoxFuture<'a, kogwistar_agent::AgentResult<Value>> {
            let transport = self.transport.clone();
            let schema = self.schema.clone();
            let namespace = self.namespace.clone();
            Box::pin(async move {
                let store = PgliteStore::new(&schema, transport)
                    .map_err(|error| kogwistar_agent::AgentError::Runtime(error.to_string()))?;
                store
                    .ensure_schema(3)
                    .await
                    .map_err(|error| kogwistar_agent::AgentError::Runtime(error.to_string()))?;

                let entity_id = request
                    .initial_state
                    .get("entity_id")
                    .and_then(Value::as_str)
                    .unwrap_or("agent-node")
                    .to_owned();

                upsert_projection_via_shared_sql(
                    &store,
                    &audit_record(&entity_id, Some(vec![0.0, 1.0, 0.0])),
                )
                .await
                .map_err(kogwistar_agent::AgentError::Runtime)?;
                store
                    .append_entity_event(
                        &namespace,
                        NewEntityEvent {
                            event_id: format!("agent-event-{entity_id}"),
                            entity_kind: "node".to_owned(),
                            entity_id: entity_id.clone(),
                            op: "UPSERT".to_owned(),
                            payload: json!({ "entity": { "id": entity_id, "type": "node" } }),
                        },
                    )
                    .await
                    .map_err(|error| kogwistar_agent::AgentError::Runtime(error.to_string()))?;

                let seq = store
                    .latest_event_seq(&namespace)
                    .await
                    .map_err(|error| kogwistar_agent::AgentError::Runtime(error.to_string()))?;

                Ok(json!({
                    "workflow_id": request.workflow_id,
                    "conversation_id": request.conversation_id,
                    "entity_id": entity_id,
                    "event_seq": seq,
                    "authority": request.authority_context,
                }))
            })
        }

        fn resume_from_latest_checkpoint<'a>(
            &'a self,
            request: AgentResumeRequest,
        ) -> BoxFuture<'a, kogwistar_agent::AgentResult<Value>> {
            Box::pin(async move {
                Ok(json!({ "resumed": true, "authority": request.authority_context }))
            })
        }
    }

    let profile = kogwistar_agent::AgentProfile {
        agent_id: "audit-agent".to_owned(),
        workflow_id: Some("audit-workflow".to_owned()),
        workflow_mode: AgentWorkflowMode::Normal,
        model_profile: "audit-profile".to_owned(),
        requested_tool_capabilities: vec!["graph.read".to_owned()],
        context_policy: Map::new(),
        budget_policy: Map::new(),
        skill_providers: Vec::new(),
        plugin_ids: Vec::new(),
        hook_ids: Vec::new(),
        whisper: Default::default(),
        acl_required: true,
    };

    let options = AgentHarnessOptions {
        known_workflows: Some(BTreeSet::from(["audit-workflow".to_owned()])),
        known_providers: None,
        known_model_profiles: Some(BTreeSet::from(["audit-profile".to_owned()])),
        known_hooks: None,
        caller_capabilities: vec!["graph.read".to_owned()],
        revoked_capabilities: Vec::new(),
        principal_id: Some("audit-principal".to_owned()),
        tenant_id: None,
        project_id: None,
        security_scope: None,
    };

    let harness = match AgentHarness::new(
        profile,
        Arc::new(AuditRuntime {
            transport,
            schema: schema.to_owned(),
            namespace,
        }),
        options,
    ) {
        Ok(harness) => harness,
        Err(error) => {
            return json!({
                "scenario": "agent",
                "checks": [check("the agent harness is constructed", false, json!({ "error": error.to_string() }))],
            });
        }
    };

    checks.push(check(
        "the agent harness exposes the attenuated capabilities",
        harness.effective_capabilities() == ["graph.read".to_owned()],
        json!({ "capabilities": harness.effective_capabilities() }),
    ));

    let mut initial_state = Map::new();
    initial_state.insert(
        "entity_id".to_owned(),
        Value::String("agent-node".to_owned()),
    );

    let outcome = harness
        .run(initial_state, "audit-conversation", None, None)
        .await;
    checks.push(check(
        "the agent harness runs the workflow",
        outcome.is_ok(),
        json!({ "error": outcome.as_ref().err().map(|error| error.to_string()) }),
    ));

    if let Ok(value) = &outcome {
        checks.push(check(
            "the workflow committed an event through the shared store",
            value["event_seq"].as_i64().is_some_and(|seq| seq >= 1),
            json!({ "result": value.clone() }),
        ));
        checks.push(check(
            "the workflow carried the authority context",
            value["authority"]["effective_capabilities"] == json!(["graph.read"])
                && value["authority"]["principal_id"] == json!("audit-principal"),
            json!({ "authority": value["authority"].clone() }),
        ));
    }

    let resumed = harness.resume_from_latest_checkpoint(None).await;
    checks.push(check(
        "the agent harness resumes from a checkpoint",
        resumed.is_ok(),
        json!({ "error": resumed.as_ref().err().map(|error| error.to_string()) }),
    ));

    json!({ "scenario": "agent", "checks": checks })
}

/// Scenario H: the persistence probe used after a reload or an abrupt
/// termination.
///
/// It only reads. It never writes, so it can observe what survived without
/// changing the state it is measuring.
pub async fn reload_probe_scenario<T: kogwistar_store_pglite::transport::PgliteTransport>(
    schema: &str,
    transport: T,
) -> Value {
    use kogwistar_store::EventReadStore;
    use kogwistar_store_pglite::store::PgliteStore;

    let mut checks = Vec::new();
    let namespace = AUDIT_NAMESPACE.to_owned();
    let store = match PgliteStore::new(schema, transport) {
        Ok(store) => store,
        Err(error) => {
            return json!({
                "scenario": "reload_probe",
                "checks": [check("the PGlite store is constructed", false, json!({ "error": error.to_string() }))],
            });
        }
    };

    let node = read_record(&store, "audit-durable-node").await;
    checks.push(check(
        "the committed node survived the restart",
        node.is_some(),
        json!({ "record": node.as_ref().map(record_json) }),
    ));
    checks.push(check(
        "the surviving node still carries its embedding and provenance",
        node.as_ref().is_some_and(|record| {
            record.embedding == Some(vec![0.5, 0.5, 0.0])
                && record.metadata.get("provenance").is_some()
        }),
        json!({ "record": node.as_ref().map(record_json) }),
    ));

    let seq = store.latest_event_seq(&namespace).await;
    checks.push(check(
        "the committed event survived the restart",
        seq.as_ref().ok().is_some_and(|value| *value >= 1),
        json!({ "seq": seq.clone().ok() }),
    ));

    json!({ "scenario": "reload_probe", "checks": checks })
}
