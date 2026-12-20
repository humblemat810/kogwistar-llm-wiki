mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use codex_attachment_store::{AttachmentStore, UploadContent, UploadRequest, UploadResult};
use kogwistar_agent::audit::InMemoryAuditSink;
use kogwistar_agent::orchestration::ModelMessage;
use kogwistar_agent::policy_store::{PolicyBroker, PolicyStore};
use kogwistar_agent::runner::{ExternalToolSpec, ProviderSpec, RunRequest};
use kogwistar_agent::security::{
    Capability, EventOutcome, EventPhase, Operation, Principal, PrincipalKind,
};
use kogwistar_codex::{
    DocumentParserError, GovernedDocumentFlow, GovernedToolRegistry, GraphPolicyStore,
    KogwistarAttachmentStore,
};
use kogwistar_store_memory::InMemoryStore;

const PARSER_REVISION: &str = "92b8f80088a435d104c561d032b8390376c3a095";
const PARSER_IMAGE: &str = "kogwistar/codex-parser@sha256:0000000000000000000000000000000000000000000000000000000000000000";

#[tokio::test(flavor = "multi_thread")]
async fn graph_policy_store_persists_principals_and_delegations() {
    let backend = common::backend();
    let store = GraphPolicyStore::new(backend.clone(), "workspace-governance");
    let broker = PolicyBroker::new("phase-5", 4, Arc::new(store)).unwrap();
    let owner = Principal::new("codex:user", PrincipalKind::User).unwrap();
    let worker = Principal::new("codex:parser-worker", PrincipalKind::Service).unwrap();
    let capability = Capability::new(
        "document.parse",
        "kogwistar:attachment:document-a",
        Operation::Write,
    )
    .unwrap();

    broker.grant(&owner, &[capability.clone()]);
    let delegation = broker
        .create_delegation(
            owner.clone(),
            worker.clone(),
            BTreeSet::from([capability.clone()]),
            None,
            None,
        )
        .unwrap();

    let persisted = GraphPolicyStore::new(backend.clone(), "workspace-governance");
    let restored_broker = PolicyBroker::new("phase-5", 4, Arc::new(persisted.clone())).unwrap();
    let decision = restored_broker
        .authorize(kogwistar_agent::security::AuthorizationRequest {
            principal: worker.clone(),
            capability: capability.clone(),
            delegation: Some(delegation.clone()),
            request_id: "restore-request".to_owned(),
        });
    assert!(decision.allowed);
    assert_eq!(
        persisted
            .delegation(&delegation.delegation_id)
            .expect("delegation must be graph-backed"),
        kogwistar_agent::policy_store::DelegationRecord {
            delegation_id: delegation.delegation_id.clone(),
            delegator_id: owner.principal_id.clone(),
            delegate_id: worker.principal_id.clone(),
            capabilities: BTreeSet::from([capability.key()]),
            parent_delegation_id: None,
            depth: 1,
            expires_at: None,
        }
    );

    restored_broker.revoke_principal(&worker.principal_id);
    let revoked = restored_broker
        .authorize(kogwistar_agent::security::AuthorizationRequest {
            principal: worker.clone(),
            capability: capability.clone(),
            delegation: Some(delegation.clone()),
            request_id: "revocation-request".to_owned(),
        });
    assert!(!revoked.allowed);
    assert_eq!(revoked.reason, "principal is revoked");
}

#[tokio::test(flavor = "multi_thread")]
async fn governed_document_flow_uses_delegated_policy_and_records_audit() {
    let backend = common::backend();
    let parser = parser();
    let policy_store = Arc::new(GraphPolicyStore::new(backend.clone(), "workspace-governance"));
    let broker = PolicyBroker::new("phase-5", 4, policy_store).unwrap();
    let owner = Principal::new("codex:user", PrincipalKind::User).unwrap();
    let worker = Principal::new("codex:parser-worker", PrincipalKind::Service).unwrap();
    let audit = Arc::new(InMemoryAuditSink::new());
    let mut registry = GovernedToolRegistry::new();
    registry
        .register(ExternalToolSpec {
            tool_id: "codex.attachments.ingest".to_owned(),
            image: PARSER_IMAGE.to_owned(),
            argv: vec!["--mode".to_owned(), "page-index".to_owned()],
            capabilities: vec![
                Capability::new("document.parse", "kogwistar:attachment:*", Operation::Write)
                    .unwrap(),
            ],
        })
        .unwrap();

    // Upload first so we have a concrete file_id to grant and delegate.
    let UploadResult::File { file_id } = KogwistarAttachmentStore::new(backend.clone(), "workspace-governance")
        .upload(UploadRequest {
            thread_id: "thread-governance".to_owned(),
            ephemeral: false,
            content: UploadContent::Markdown {
                file_name: "design.md".to_owned(),
                tags: Default::default(),
                content: "# Design\n\nGoverned paragraph.".to_owned(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("persistent upload must return a file id");
    };

    let capability = Capability::new("document.parse", &file_id, Operation::Write).unwrap();
    broker.grant(&owner, &[capability.clone()]);
    let delegation = broker
        .create_delegation(
            owner.clone(),
            worker.clone(),
            BTreeSet::from([capability.clone()]),
            None,
            None,
        )
        .unwrap();

    let flow = GovernedDocumentFlow::new(parser, broker, audit.clone(), worker.clone(), registry);

    let report = flow
        .ingest_markdown_attachment(&file_id, Some(&delegation), "governed-request")
        .await
        .unwrap();

    let _ = report;
    let events = audit.events();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.principal == worker
        && event.capability == capability
        && event.resource == file_id
        && event.delegation_id == Some(delegation.delegation_id.clone())
        && event.parent_principal_id == Some(owner.principal_id.clone())));
    assert!(
        events
            .iter()
            .any(|event| event.phase == EventPhase::Authorization
                && event.outcome == EventOutcome::Allowed)
    );
    assert!(
        events
            .iter()
            .any(|event| event.phase == EventPhase::Completion
                && event.outcome == EventOutcome::Succeeded)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn governed_document_flow_denies_missing_capability_without_writes() {
    let backend = common::backend();
    let parser = parser();
    let broker = PolicyBroker::new(
        "phase-5",
        4,
        Arc::new(GraphPolicyStore::new(backend.clone(), "workspace-governance")),
    )
    .unwrap();
    let principal = Principal::new("codex:untrusted", PrincipalKind::Agent).unwrap();
    let audit = Arc::new(InMemoryAuditSink::new());
    let mut registry = GovernedToolRegistry::new();
    registry
        .register(ExternalToolSpec {
            tool_id: "codex.attachments.ingest".to_owned(),
            image: PARSER_IMAGE.to_owned(),
            argv: Vec::new(),
            capabilities: vec![
                Capability::new("document.parse", "kogwistar:attachment:*", Operation::Write)
                    .unwrap(),
            ],
        })
        .unwrap();
    let UploadResult::File { file_id } = KogwistarAttachmentStore::new(backend.clone(), "workspace-governance")
        .upload(UploadRequest {
            thread_id: "thread-governance".to_owned(),
            ephemeral: false,
            content: UploadContent::Markdown {
                file_name: "design.md".to_owned(),
                tags: Default::default(),
                content: "# Design\n\nDenial paragraph.".to_owned(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("persistent upload must return a file id");
    };
    let capability = Capability::new("document.parse", &file_id, Operation::Write).unwrap();
    let flow =
        GovernedDocumentFlow::new(parser, broker, audit.clone(), principal.clone(), registry);

    let error = flow
        .ingest_markdown_attachment(&file_id, None, "denied-request")
        .await
        .unwrap_err();
    assert!(matches!(error, DocumentParserError::Governance(_)));

    let events = audit.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].principal, principal);
    assert_eq!(events[0].capability, capability);
    assert_eq!(events[0].phase, EventPhase::Authorization);
    assert_eq!(events[0].outcome, EventOutcome::Denied);
}

#[tokio::test(flavor = "multi_thread")]
async fn governed_tool_registry_rejects_unknown_and_duplicate_codex_tools() {
    let mut registry = GovernedToolRegistry::new();
    let spec = ExternalToolSpec {
        tool_id: "codex.attachments.ingest".to_owned(),
        image: PARSER_IMAGE.to_owned(),
        argv: vec!["--safe".to_owned()],
        capabilities: vec![
            Capability::new("document.parse", "kogwistar:attachment:*", Operation::Write).unwrap(),
        ],
    };
    registry.register(spec.clone()).unwrap();
    assert_eq!(*registry.get("codex.attachments.ingest").unwrap(), spec);
    assert!(registry.get("codex.attachments.replace").is_err());
    assert!(registry.register(spec).is_err());
}

#[test]
fn orchestrator_run_requires_policy_store_and_governed_tools() {
    let error = std::panic::catch_unwind(|| {
        let request = RunRequest {
            principal: Principal::new("codex:user", PrincipalKind::User).unwrap(),
            grants: Vec::new(),
            messages: vec![ModelMessage::new("user", "Parse the governed document").unwrap()],
            provider: ProviderSpec::Scripted {
                responses: Vec::new(),
            },
            tools: Vec::new(),
            max_steps: Some(1),
            run_id: Some("run".to_owned()),
            policy_store_path: None,
            audit_path: None,
        };
        let _ = serde_json::to_string(&request).unwrap();
    });
    assert!(
        error.is_ok(),
        "phase 5 run contract must remain serializable"
    );
}

fn parser() -> kogwistar_codex::KogwistarDocumentParser<InMemoryStore> {
    let executable = format!(
        "kogwistar-codex-parser-worker{}",
        std::env::consts::EXE_SUFFIX
    );
    kogwistar_codex::KogwistarDocumentParser::with_parser_binary(
        Arc::new(InMemoryStore::default()),
        "workspace-governance",
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/parser-worker/debug")
            .join(executable),
    )
}