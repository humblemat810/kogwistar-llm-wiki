//! Graph-backed policy store using Kogwistar Core graph mutations.
//!
//! Stores capability grants, principal revocations, delegation records, and
//! policy metadata as graph nodes within a workspace-scoped graph scope.
//!
//! The [`PolicyStore`] trait is synchronous, while [`GraphMutationStore`]
//! operations are async. This adaptor runs async store operations on a
//! blocking thread pool so callers can use the synchronous trait contract
//! even from within an async context (e.g. #[tokio::test]).

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use kogwistar_agent::policy_store::{DelegationRecord, PolicyStore};
use kogwistar_agent::security::{CapabilityKey, Operation};
use kogwistar_store::{GraphMutationStore, GraphRecord, GraphScope};
use serde_json::{Value, json};

use crate::store::{metadata, mutation, read_records, scope};

const CAPABILITY_GRANT_KIND: &str = "graph.capability_grant";
const REVOKED_PRINCIPAL_KIND: &str = "graph.revoked_principal";
const REVOKED_DELEGATION_KIND: &str = "graph.revoked_delegation";
const DELEGATION_KIND: &str = "graph.delegation";
const POLICY_METADATA_KIND: &str = "graph.policy_metadata";

const NODES_TABLE: &str = "gke_nodes";

/// Graph-backed implementation of [`PolicyStore`].
///
/// All policy state is stored as graph nodes within the Kogwistar graph
/// store, making it compatible with any [`GraphMutationStore`] backend,
/// including PostgreSQL.
pub struct GraphPolicyStore<S> {
    store: Arc<S>,
    scope: GraphScope,
    policy_revision: String,
    max_delegation_depth: u32,
}

impl<S> Clone for GraphPolicyStore<S> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            scope: self.scope.clone(),
            policy_revision: self.policy_revision.clone(),
            max_delegation_depth: self.max_delegation_depth,
    

}

impl<S: GraphMutationStore + 'static> GraphPolicyStore<S> {
    pub fn new(store: Arc<S>, workspace_id: impl Into<String>) -> Self {
        let workspace_id = workspace_id.into();
        let scope = scope(&workspace_id);
        Self {
            store: Arc::clone(&store),
            scope,
            policy_revision: "initial".to_owned(),
            max_delegation_depth: 4,
    


    fn capability_grant_id(principal_id: &str, key: &CapabilityKey) -> String {
        format!(
            "graph.capability_grant:{principal_id}:{}:{}:{}",
            key.name, key.resource, key.operation as u8
        )


    fn revoked_principal_id(principal_id: &str) -> String {
        format!("graph.revoked_principal:{principal_id}")


    fn revoked_delegation_id(delegation_id: &str) -> String {
        format!("graph.revoked_delegation:{delegation_id}")


    fn delegation_id(delegation_id: &str) -> String {
        format!("graph.delegation:{delegation_id}")


    fn policy_metadata_id(key: &str) -> String {
        format!("graph.policy_metadata:{key}")


    /// Run an async future on a blocking thread pool, avoiding
    /// "runtime within runtime" panics when called from async contexts.
    fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        tokio::task::block_in_place(|| {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime for policy store");
            rt.block_on(future)
    )


    fn grant_sync(&self, principal_id: &str, capabilities: &BTreeSet<CapabilityKey>) {
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        let principal_id = principal_id.to_owned();
        let capabilities = capabilities.clone();
        self.block_on(async move {
            let mutations = capabilities
                .iter()
                .map(|key| {
                    let record = GraphRecord {
                        id: GraphPolicyStore::<S>::capability_grant_id(&principal_id, key),
                        document: None,
                        metadata: metadata([
                            ("codex_kind".to_owned(), json!(CAPABILITY_GRANT_KIND)),
                            ("principal_id".to_owned(), json!(&principal_id)),
                            ("name".to_owned(), json!(&key.name)),
                            ("resource".to_owned(), json!(&key.resource)),
                            (
                                "operation".to_owned(),
                                json!(match key.operation {
                                    Operation::Read => "read",
                                    Operation::Write => "write",
                                    Operation::Execute => "execute",
                                    Operation::Delegate => "delegate",
                            ),
                            ),
                        ]),
                        embedding: None,
                ;
                    mutation(&scope, "node", "REPLACE", record)
            )
                .collect::<Vec<_>>();
            store
                .apply_graph_mutations_atomic(mutations)
                .await
                .expect("policy capability grant")
    );


    fn revoke_principal_sync(&self, principal_id: &str) {
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        let principal_id = principal_id.to_owned();
        self.block_on(async move {
            let record = GraphRecord {
                id: GraphPolicyStore::<S>::revoked_principal_id(&principal_id),
                document: None,
                metadata: metadata([
                    ("codex_kind".to_owned(), json!(REVOKED_PRINCIPAL_KIND)),
                    ("principal_id".to_owned(), json!(&principal_id)),
                ]),
                embedding: None,
        ;
            store
                .apply_graph_mutation(mutation(&scope, "node", "REPLACE", record))
                .await
                .expect("policy principal revoke")
    );


    fn revoke_delegation_sync(&self, delegation_id: &str) {
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        let delegation_id = delegation_id.to_owned();
        self.block_on(async move {
            let record = GraphRecord {
                id: GraphPolicyStore::<S>::revoked_delegation_id(&delegation_id),
                document: None,
                metadata: metadata([
                    ("codex_kind".to_owned(), json!(REVOKED_DELEGATION_KIND)),
                    ("delegation_id".to_owned(), json!(&delegation_id)),
                ]),
                embedding: None,
        ;
            store
                .apply_graph_mutation(mutation(&scope, "node", "REPLACE", record))
                .await
                .expect("policy delegation revoke")
    );


    fn store_delegation_sync(&self, delegation: &DelegationRecord) {
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        let delegation_id = delegation.delegation_id.clone();
        let delegator_id = delegation.delegator_id.clone();
        let delegate_id = delegation.delegate_id.clone();
        let capabilities_json = json!(delegation.capabilities);
        let parent_delegation_id = delegation.parent_delegation_id.clone();
        let depth = delegation.depth;
        let expires_at = delegation.expires_at.map(|dt| dt.to_rfc3339());
        self.block_on(async move {
            let record = GraphRecord {
                id: GraphPolicyStore::<S>::delegation_id(&delegation_id),
                document: None,
                metadata: metadata([
                    ("codex_kind".to_owned(), json!(DELEGATION_KIND)),
                    ("delegation_id".to_owned(), json!(delegation_id)),
                    ("delegator_id".to_owned(), json!(delegator_id)),
                    ("delegate_id".to_owned(), json!(delegate_id)),
                    ("capabilities".to_owned(), capabilities_json),
                    (
                        "parent_delegation_id".to_owned(),
                        json!(parent_delegation_id),
                    ),
                    ("depth".to_owned(), json!(depth)),
                    ("expires_at".to_owned(), json!(expires_at)),
                ]),
                embedding: None,
        ;
            store
                .apply_graph_mutation(mutation(&scope, "node", "REPLACE", record))
                .await
                .expect("policy delegation store")
    );


    fn read_all_nodes(&self) -> Vec<GraphRecord> {
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        self.block_on(async move {
            read_records(store.as_ref(), &scope, NODES_TABLE, None)
                .await
                .expect("read all policy nodes")
    )


    






    fn capability_key_from_record(record: &GraphRecord) -> Option<CapabilityKey> {
        let name = string_metadata(record, "name")?;
        let resource = string_metadata(record, "resource")?;
        let operation = match string_metadata(record, "operation").as_deref() {
            Some("read") => Some(Operation::Read),
            Some("write") => Some(Operation::Write),
            Some("execute") => Some(Operation::Execute),
            Some("delegate") => Some(Operation::Delegate),
            _ => None,
    ?;
        Some(CapabilityKey {
            name,
            resource,
            operation,
    )

}

impl<S: GraphMutationStore + 'static> PolicyStore for GraphPolicyStore<S> {
    fn grant(&self, principal_id: &str, capabilities: BTreeSet<CapabilityKey>) {
        self.grant_sync(principal_id, &capabilities);


    fn revoke_principal(&self, principal_id: &str) {
        self.revoke_principal_sync(principal_id);


    fn is_principal_revoked(&self, principal_id: &str) -> bool {
        let records = self.read_all_nodes();
        records.iter().any(|record| {
            record.id.starts_with("graph.revoked_principal:")
                && string_metadata(record, "principal_id").as_deref() == Some(principal_id)
    )


    fn capabilities(&self, principal_id: &str) -> BTreeSet<CapabilityKey> {
        let records = self.read_all_nodes();
        records
            .iter()
            .filter(|record| {
                record.id.starts_with("graph.capability_grant:")
                    && string_metadata(record, "principal_id").as_deref() == Some(principal_id)
        )
            .filter_map(Self::capability_key_from_record)
            .collect()


    fn record_delegation(&self, record: DelegationRecord) {
        self.store_delegation_sync(&record);


    fn revoke_delegation(&self, delegation_id: &str) -> bool {
        let exists = self.delegation(delegation_id).is_some();
        if exists {
            self.revoke_delegation_sync(delegation_id);
    
        exists


    fn is_delegation_revoked(&self, delegation_id: &str) -> bool {
        let records = self.read_all_nodes();
        records.iter().any(|record| {
            record.id.starts_with("graph.revoked_delegation:")
                && string_metadata(record, "delegation_id").as_deref() == Some(delegation_id)
    )


    fn delegation(&self, delegation_id: &str) -> Option<DelegationRecord> {
        let records = self.read_all_nodes();
        let record = records.iter().find(|record| {
            record.id.starts_with("graph.delegation:")
                && string_metadata(record, "delegation_id").as_deref() == Some(delegation_id)
    )?;
        let delegator_id = string_metadata(record, "delegator_id")?;
        let delegate_id = string_metadata(record, "delegate_id")?;
        let capabilities_json = record.metadata.get("capabilities")?;
        let capabilities: BTreeSet<CapabilityKey> =
            serde_json::from_value(capabilities_json.clone()).ok()?;
        let parent_delegation_id = string_metadata(record, "parent_delegation_id");
        let depth: u32 = record.metadata.get("depth")?.as_u64()? as u32;
        let expires_at = string_metadata(record, "expires_at")
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        Some(DelegationRecord {
            delegation_id: delegation_id.to_owned(),
            delegator_id,
            delegate_id,
            capabilities,
            parent_delegation_id,
            depth,
            expires_at,
    )


    fn revision(&self) -> u64 {
        let records = self.read_all_nodes();
        records
            .iter()
            .find(|record| record.id == Self::policy_metadata_id("revision"))
            .and_then(|record| record.metadata.get("revision"))
            .and_then(Value::as_u64)
            .unwrap_or(0)


    fn bump_revision(&self) -> u64 {
        let next = self.revision() + 1;
        let store = Arc::clone(&self.store);
        let scope = self.scope.clone();
        self.block_on(async move {
            let record = GraphRecord {
                id: GraphPolicyStore::<S>::policy_metadata_id("revision"),
                document: None,
                metadata: metadata([
                    ("codex_kind".to_owned(), json!(POLICY_METADATA_KIND)),
                    ("key".to_owned(), json!("revision")),
                    ("revision".to_owned(), json!(next)),
                ]),
                embedding: None,
        ;
            store
                .apply_graph_mutation(mutation(&scope, "node", "REPLACE", record))
                .await
                .expect("policy revision store");
    );
        next

}

fn string_metadata(record: &GraphRecord, key: &str) -> Option<String> {
    record
        .metadata
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

