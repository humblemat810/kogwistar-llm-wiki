//! Rust port of the workspace-scoped advisory curation guideline contract
//! (``doc/adr_curation_guideline_soft_prompt_layer.md`` steps 1-4, mirrored by
//! step 5). Mirrors Python ``src/kogwistar_llm_wiki/curation_guideline.py``.
//!
//! This is the contract surface the Rust port shares with Python: the guideline
//! artifact travels as plain data, the content digest is byte-identical across
//! languages, the rendered guidance block is byte-identical, and the
//! provenance stamp carries the same ``guideline_digest``/``version`` shape.
//! Per the ADR never-validate rule the guideline is advisory prompt context
//! only; it never validates, never rejects, and never crosses a workspace ACL
//! boundary. The hard structural authority remains the kogwistar core ontology.
//!
//! Scope note: the Rust port has no runtime maintenance seam with a system
//! prompt yet (``structured_runner`` is an echo stub and ``llm_client`` passes
//! prompts through unchanged), so step 5 mirrors the contract (data + digest +
//! render + stamp) rather than wiring live prompt injection. When a Rust prompt
//! seam lands it consumes ``render_guidance_block`` exactly as the Python app
//! layer does, with no divergence in prompt context assembly.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The single header line every guidance block carries, byte-identical to
/// Python ``render_guidance_block``. Kept on one line so the literal is not
/// reformatted across languages.
pub const GUIDANCE_BLOCK_HEADER: &str = "Curation guideline (advisory; biases curation attention only and never overrides schema, ACL, provenance, transaction, or validation rules):";

/// Advisory vocabulary preferences; never a type system (mirrors Python
/// ``OrientationHints``). ``salience`` lists concepts to surface more; ``demote``
/// lists concepts to de-emphasise. Both are free-form and never used to validate
/// or filter structured output.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
// Python ``OrientationHints`` sets ``extra="forbid"``; an artifact with an
// unknown key is invalid and must read as absent, not be served.
#[serde(deny_unknown_fields)]
pub struct OrientationHints {
    #[serde(default)]
    pub salience: Vec<String>,
    #[serde(default)]
    pub demote: Vec<String>,
}

/// A workspace-scoped, advisory behavioural guideline for curation (mirrors
/// Python ``CurationGuideline``). Immutable and self-describing:
/// ``guideline_digest`` is a content digest so later provenance stamping can
/// trace which bias shaped a curated artifact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
// Python ``CurationGuideline`` sets ``extra="forbid"`` (see ``model_config``);
// mirror that strictness so a foreign-shaped artifact degrades to absent on
// read instead of being partially served.
#[serde(deny_unknown_fields)]
pub struct CurationGuideline {
    pub version: u32,
    pub workspace_id: String,
    pub guideline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_guideline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curation_guideline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation_hints: Option<OrientationHints>,
    pub guideline_digest: String,
    pub updated_at_ms: i64,
}

/// Selects the attention section rendered by a scoped seam (ADR Revision 1).
/// Curation seams pass ``Curation`` and never read the extraction section;
/// parser/extraction seams pass ``Extraction``.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuidanceScope {
    Extraction,
    Curation,
}

/// Descriptive provenance stamp recorded on a maintenance event when a
/// guideline was in effect (ADR step 4). Mirrors the Python
/// ``{"guideline_digest": ..., "version": ...}`` mapping.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GuidanceStamp {
    pub guideline_digest: String,
    pub version: u32,
}

fn clean_hints(items: &[String]) -> Vec<Value> {
    items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| Value::from(item.to_owned()))
        .collect()
}

fn normalized_digest_payload(
    version: u32,
    guideline: &str,
    extraction_guideline: Option<&str>,
    curation_guideline: Option<&str>,
    orientation_hints: Option<&OrientationHints>,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("version".to_owned(), Value::from(version));
    payload.insert("guideline".to_owned(), Value::from(guideline.trim()));
    // Scoped sections join the normalized payload only when present, so
    // unscoped artifacts keep the exact pre-Revision-1 digest.
    if let Some(extraction) = extraction_guideline {
        payload.insert(
            "extraction_guideline".to_owned(),
            Value::from(extraction.trim()),
        );
    }
    if let Some(curation) = curation_guideline {
        payload.insert(
            "curation_guideline".to_owned(),
            Value::from(curation.trim()),
        );
    }
    if let Some(hints) = orientation_hints {
        payload.insert(
            "salience".to_owned(),
            Value::Array(clean_hints(&hints.salience)),
        );
        payload.insert(
            "demote".to_owned(),
            Value::Array(clean_hints(&hints.demote)),
        );
    }
    payload
}

/// Return a canonical ``sha256:`` digest over normalized guideline content.
/// Byte-identical to Python ``compute_guideline_digest``: equivalent content
/// (modulo surrounding whitespace and blank hint entries) yields the same
/// digest.
///
/// Parity mechanism: ``serde_json::Map`` is a ``BTreeMap``, so keys serialize
/// sorted (matching Python ``sort_keys=True``); ``serde_json`` emits compact
/// ``(",", ":")`` separators and raw UTF-8 for non-ASCII (matching Python
/// ``separators=(",", ":")`` + ``ensure_ascii=False``).
pub fn compute_guideline_digest(
    version: u32,
    guideline: &str,
    extraction_guideline: Option<&str>,
    curation_guideline: Option<&str>,
    orientation_hints: Option<&OrientationHints>,
) -> String {
    let payload = normalized_digest_payload(
        version,
        guideline,
        extraction_guideline,
        curation_guideline,
        orientation_hints,
    );
    let canonical = serde_json::to_string(&payload).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Construct a guideline artifact, computing its content digest (mirrors Python
/// ``build_curation_guideline``; the caller supplies ``updated_at_ms`` so the
/// function stays pure).
#[allow(clippy::too_many_arguments)]
pub fn build_curation_guideline(
    workspace_id: &str,
    guideline: &str,
    extraction_guideline: Option<&str>,
    curation_guideline: Option<&str>,
    orientation_hints: Option<OrientationHints>,
    version: u32,
    updated_at_ms: i64,
) -> CurationGuideline {
    let guideline_digest = compute_guideline_digest(
        version,
        guideline,
        extraction_guideline,
        curation_guideline,
        orientation_hints.as_ref(),
    );
    CurationGuideline {
        version,
        workspace_id: workspace_id.to_owned(),
        guideline: guideline.to_owned(),
        extraction_guideline: extraction_guideline.map(str::to_owned),
        curation_guideline: curation_guideline.map(str::to_owned),
        orientation_hints,
        guideline_digest,
        updated_at_ms,
    }
}

/// Return the effective guideline text for ``scope`` (mirrors Python
/// ``_scoped_text``). A scoped seam renders its own section when present and
/// non-empty; the shared ``guideline`` is the scope-local fallback. ``None``
/// (unscoped) always renders the shared text.
pub fn scoped_text(guideline: &CurationGuideline, scope: Option<GuidanceScope>) -> &str {
    match scope {
        Some(GuidanceScope::Extraction) => {
            if let Some(scoped) = guideline.extraction_guideline.as_deref() {
                let scoped = scoped.trim();
                if !scoped.is_empty() {
                    return scoped;
                }
            }
        }
        Some(GuidanceScope::Curation) => {
            if let Some(scoped) = guideline.curation_guideline.as_deref() {
                let scoped = scoped.trim();
                if !scoped.is_empty() {
                    return scoped;
                }
            }
        }
        None => {}
    }
    guideline.guideline.trim()
}

/// Render the advisory guidance block appended after a system prompt (mirrors
/// Python ``render_guidance_block``). Returns ``None`` when no guideline is
/// present so callers leave prompts byte-identical. The block is advisory
/// prompt context only; it is never used for validation or authorization.
pub fn render_guidance_block(
    guideline: Option<&CurationGuideline>,
    scope: Option<GuidanceScope>,
) -> Option<String> {
    let guideline = guideline?;
    let mut lines = vec![
        GUIDANCE_BLOCK_HEADER.to_owned(),
        scoped_text(guideline, scope).to_owned(),
    ];
    if let Some(hints) = guideline.orientation_hints.as_ref() {
        let salience: Vec<&str> = hints
            .salience
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .collect();
        let demote: Vec<&str> = hints
            .demote
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .collect();
        if !salience.is_empty() {
            lines.push(format!("Prefer surfacing: {}.", salience.join(", ")));
        }
        if !demote.is_empty() {
            lines.push(format!("De-emphasize: {}.", demote.join(", ")));
        }
    }
    Some(lines.join("\n"))
}

/// Resolve the descriptive provenance stamp for a workspace guideline (ADR step
/// 4, mirrors Python ``resolve_guidance_stamp``). An empty workspace id or an
/// absent guideline degrades to ``None`` so stamping never becomes a hard
/// dependency of an operation. The stamp never participates in authorization,
/// validation, or any decision outcome.
///
/// Unlike Python (which resolves through a ``PromptGuidance`` seam), the Rust
/// port receives the already-resolved guideline; resolution/authorization
/// remains the caller's responsibility, exactly as the Python store boundary is.
pub fn resolve_guidance_stamp(
    guideline: Option<&CurationGuideline>,
    workspace_id: &str,
) -> Option<GuidanceStamp> {
    if workspace_id.is_empty() {
        return None;
    }
    let guideline = guideline?;
    Some(GuidanceStamp {
        guideline_digest: guideline.guideline_digest.clone(),
        version: guideline.version,
    })
}

/// Mirror the Pydantic field constraints on Python ``CurationGuideline``
/// (``min_length=1`` on the text fields, ``ge=1`` on ``version``, ``ge=0`` on
/// ``updated_at_ms``): an artifact violating them is invalid and reads as
/// absent rather than being served.
fn guideline_is_valid(guideline: &CurationGuideline) -> bool {
    !guideline.workspace_id.is_empty()
        && !guideline.guideline.is_empty()
        && !guideline.guideline_digest.is_empty()
        && guideline.version >= 1
        && guideline.updated_at_ms >= 0
}

/// Per-workspace guideline artifact storage under the data dir (mirrors
/// Python ``CurationGuidelineStore`` in
/// ``src/kogwistar_llm_wiki/curation_guideline.py``).
///
/// Modeled on the Python store: one JSON file per workspace, corrupt-tolerant
/// reads (a missing, corrupt, invalid, or workspace-mismatched file reads as
/// ``None`` rather than raising, so prompt building never breaks), and
/// atomic writes through a ``.tmp`` sibling plus rename - the same pattern
/// ``InMemoryCliRuntime::save_to_path`` uses in this crate. Python serializes
/// with sorted keys and explicit nulls; the Rust store writes compact JSON
/// that omits null optional keys. Both readers tolerate either shape and the
/// digests are byte-identical, so an artifact written by either side keeps
/// its provenance stamp valid (frozen by
/// ``tests/unit/test_curation_guideline_cross_language.py`` and the Rust
/// store tests below).
#[derive(Debug)]
pub struct CurationGuidelineStore {
    root: PathBuf,
    write_lock: Mutex<()>,
}

impl CurationGuidelineStore {
    /// Open the store rooted at ``<data_dir>/curation`` (mirrors Python
    /// ``CurationGuidelineStore.__init__``).
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            root: data_dir.as_ref().join("curation"),
            write_lock: Mutex::new(()),
        }
    }

    /// Mirror Python ``CurationGuidelineStore._path``:
    /// ``<root>/<safe>--<sha256[:16]>.json`` where filename-unsafe characters
    /// collapse to ``_`` (capped at 64 chars; an empty name falls back to
    /// ``ws``) and the digest covers the raw workspace id bytes.
    pub fn path(&self, workspace_id: &str) -> PathBuf {
        let safe: String = workspace_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                    ch
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        let safe = if safe.is_empty() { "ws" } else { safe.as_str() };
        let digest = hex::encode(Sha256::digest(workspace_id.as_bytes()));
        let digest: String = digest.chars().take(16).collect();
        self.root.join(format!("{safe}--{digest}.json"))
    }

    /// Mirror Python ``CurationGuidelineStore.read``: return the guideline
    /// for ``workspace_id``, or ``None`` if absent. A missing, unreadable,
    /// corrupt, non-object, invalid, or workspace-mismatched file all degrade
    /// to ``None``; this never raises.
    pub fn read(&self, workspace_id: &str) -> Option<CurationGuideline> {
        let raw = fs::read_to_string(self.path(workspace_id)).ok()?;
        let value: Value = serde_json::from_str(&raw).ok()?;
        if !value.is_object() {
            return None;
        }
        let guideline: CurationGuideline = serde_json::from_value(value).ok()?;
        if !guideline_is_valid(&guideline) {
            return None;
        }
        // Workspace isolation: never serve a guideline bound to another workspace.
        if guideline.workspace_id != workspace_id {
            return None;
        }
        Some(guideline)
    }

    /// Mirror Python ``CurationGuidelineStore.curation_guideline`` (the
    /// ``PromptGuidance`` seam): delegates to ``read``.
    pub fn curation_guideline(&self, workspace_id: &str) -> Option<CurationGuideline> {
        self.read(workspace_id)
    }

    /// Mirror Python ``CurationGuidelineStore.write``: persist ``guideline``
    /// atomically for its own workspace. A blank ``workspace_id`` is rejected
    /// (Python raises ``ValueError``); the payload is written to a ``.tmp``
    /// sibling and renamed into place.
    pub fn write(&self, guideline: &CurationGuideline) -> io::Result<()> {
        if guideline.workspace_id.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "guideline requires a non-empty workspace_id",
            ));
        }
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        fs::create_dir_all(&self.root)?;
        let path = self.path(&guideline.workspace_id);
        let payload = serde_json::to_vec(guideline)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut temp_name = path.as_os_str().to_os_string();
        temp_name.push(".tmp");
        let temp = PathBuf::from(temp_name);
        fs::write(&temp, &payload)?;
        fs::rename(&temp, &path)?;
        Ok(())
    }

    /// Mirror Python ``CurationGuidelineStore.clear``: remove the guideline
    /// for ``workspace_id``; idempotent (a missing file is not an error).
    pub fn clear(&self, workspace_id: &str) -> io::Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match fs::remove_file(self.path(workspace_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures computed from src/kogwistar_llm_wiki/curation_guideline.py
    // (Python 3.13, branch docs/curation-guideline-adr). They pin byte parity:
    // the Rust digest/render/stamp output must equal these Python values.
    const DIGEST_UNSCOPED: &str =
        "sha256:29947a207b48e4f9201b2f7605b0f24bd04ed3324ece3694502377559d654a20";
    const DIGEST_SCOPED: &str =
        "sha256:30ec275197927b02ee6161963c3d62ba9da82049c457e0a0ab2b8a15b90b5ccf";
    const DIGEST_HINTS: &str =
        "sha256:4d789a50d4c545f7145a58b70ebfc6753267ab34d7f71e8502eb5f40aa53d1fb";
    const DIGEST_UNICODE: &str =
        "sha256:bede4a71d7f0e6b84ddcb8464396b07a5bd601515521dbc368e7bba58bdf5154";
    const RENDER_CURATION: &str = "Curation guideline (advisory; biases curation attention only and never overrides schema, ACL, provenance, transaction, or validation rules):\nCurate durable practices.\nPrefer surfacing: vendor names.";
    const RENDER_EXTRACTION_FALLBACK: &str = "Curation guideline (advisory; biases curation attention only and never overrides schema, ACL, provenance, transaction, or validation rules):\nShared fallback text.";
    const RENDER_HINTS_UNSCOPED: &str = "Curation guideline (advisory; biases curation attention only and never overrides schema, ACL, provenance, transaction, or validation rules):\nbase guideline\nPrefer surfacing: a, b.";
    const RENDER_UNICODE: &str = "Curation guideline (advisory; biases curation attention only and never overrides schema, ACL, provenance, transaction, or validation rules):\n优先提取流程概念，降低实例实体权重。";

    fn scoped_guideline() -> CurationGuideline {
        build_curation_guideline(
            "ws-fixture",
            "Summarize toward reusable practices.",
            Some("Extract procedures and steps."),
            Some("  Curate durable practices.  "),
            Some(OrientationHints {
                salience: vec!["vendor names".to_owned(), "  ".to_owned()],
                demote: vec![],
            }),
            2,
            1700000000001,
        )
    }

    #[test]
    fn digest_unscoped_matches_python_fixture() {
        // Surrounding whitespace must collapse to the Python fixture digest.
        let padded = compute_guideline_digest(
            1,
            "  Prefer process concepts over instance entities.  ",
            None,
            None,
            None,
        );
        let trimmed = compute_guideline_digest(
            1,
            "Prefer process concepts over instance entities.",
            None,
            None,
            None,
        );
        assert_eq!(padded, DIGEST_UNSCOPED);
        assert_eq!(trimmed, DIGEST_UNSCOPED);
        assert_eq!(padded, trimmed);
    }

    #[test]
    fn digest_scoped_sections_match_python_fixture() {
        let digest = compute_guideline_digest(
            2,
            "Summarize toward reusable practices.",
            Some("Extract procedures and steps."),
            Some("  Curate durable practices.  "),
            Some(&OrientationHints {
                salience: vec!["vendor names".to_owned(), "".to_owned()],
                demote: vec!["  ".to_owned()],
            }),
        );
        assert_eq!(digest, DIGEST_SCOPED);
    }

    #[test]
    fn digest_orientation_hints_match_python_fixture() {
        let digest = compute_guideline_digest(
            1,
            "base guideline",
            None,
            None,
            Some(&OrientationHints {
                salience: vec!["a".to_owned(), "b".to_owned()],
                demote: vec![],
            }),
        );
        assert_eq!(digest, DIGEST_HINTS);
    }

    #[test]
    fn digest_normalization_matches_python() {
        // Blank hint entries are stripped/ignored: ("a", "  ") == ("a",).
        let with_blank = compute_guideline_digest(
            1,
            "g",
            None,
            None,
            Some(&OrientationHints {
                salience: vec!["a".to_owned(), "  ".to_owned()],
                demote: vec![],
            }),
        );
        let without_blank = compute_guideline_digest(
            1,
            "g",
            None,
            None,
            Some(&OrientationHints {
                salience: vec!["a".to_owned()],
                demote: vec![],
            }),
        );
        assert_eq!(with_blank, without_blank);
    }

    #[test]
    fn digest_unicode_matches_python_fixture() {
        // ensure_ascii=False keeps raw UTF-8; serde_json must match byte-for-byte.
        let digest =
            compute_guideline_digest(1, "优先提取流程概念，降低实例实体权重。", None, None, None);
        assert_eq!(digest, DIGEST_UNICODE);
    }

    #[test]
    fn render_none_leaves_prompt_byte_identical() {
        assert_eq!(render_guidance_block(None, None), None);
        assert_eq!(
            render_guidance_block(None, Some(GuidanceScope::Curation)),
            None
        );
        assert_eq!(
            render_guidance_block(None, Some(GuidanceScope::Extraction)),
            None
        );
    }

    #[test]
    fn render_curation_scope_matches_python_fixture() {
        let guideline = scoped_guideline();
        let rendered = render_guidance_block(Some(&guideline), Some(GuidanceScope::Curation));
        assert_eq!(rendered.as_deref(), Some(RENDER_CURATION));
    }

    #[test]
    fn render_extraction_scope_and_fallback_match_python() {
        // No extraction section -> falls back to the shared trimmed text.
        let fallback = build_curation_guideline(
            "ws-fixture",
            "  Shared fallback text.  ",
            None,
            None,
            None,
            1,
            1700000000003,
        );
        let rendered = render_guidance_block(Some(&fallback), Some(GuidanceScope::Extraction));
        assert_eq!(rendered.as_deref(), Some(RENDER_EXTRACTION_FALLBACK));
        // Extraction section present -> scoped text is rendered, not the shared text.
        let guideline = scoped_guideline();
        let rendered = render_guidance_block(Some(&guideline), Some(GuidanceScope::Extraction));
        // Orientation hints still render after the scoped text (scope selects the
        // text section only; hint lines are scope-independent), mirroring Python.
        let expected = format!(
            "{GUIDANCE_BLOCK_HEADER}\nExtract procedures and steps.\nPrefer surfacing: vendor names."
        );
        assert_eq!(rendered.as_deref(), Some(expected.as_str()));
        assert!(!rendered.unwrap().contains("Curate durable practices."));
    }

    #[test]
    fn render_orientation_hints_lines_match_python() {
        let hints = build_curation_guideline(
            "ws-fixture",
            "base guideline",
            None,
            None,
            Some(OrientationHints {
                salience: vec!["a".to_owned(), "b".to_owned()],
                demote: vec![],
            }),
            1,
            1700000000002,
        );
        let rendered = render_guidance_block(Some(&hints), None);
        assert_eq!(rendered.as_deref(), Some(RENDER_HINTS_UNSCOPED));
        // A non-empty demote list renders the de-emphasize line; empty does not.
        let demoted = build_curation_guideline(
            "ws-fixture",
            "g",
            None,
            None,
            Some(OrientationHints {
                salience: vec![],
                demote: vec!["noise".to_owned()],
            }),
            1,
            1700000000005,
        );
        let rendered = render_guidance_block(Some(&demoted), None).unwrap();
        assert!(rendered.contains("De-emphasize: noise."));
        assert!(!rendered.contains("Prefer surfacing"));
    }

    #[test]
    fn render_unicode_matches_python_fixture() {
        let guideline = build_curation_guideline(
            "ws-fixture",
            "优先提取流程概念，降低实例实体权重。",
            None,
            None,
            None,
            1,
            1700000000004,
        );
        let rendered = render_guidance_block(Some(&guideline), None);
        assert_eq!(rendered.as_deref(), Some(RENDER_UNICODE));
    }

    #[test]
    fn stamp_matches_python_fixture() {
        let guideline = scoped_guideline();
        let stamp = resolve_guidance_stamp(Some(&guideline), "ws-fixture");
        assert_eq!(
            stamp,
            Some(GuidanceStamp {
                guideline_digest: DIGEST_SCOPED.to_owned(),
                version: 2,
            })
        );
        // The stamp serializes to the Python {"guideline_digest", "version"} shape.
        let json = serde_json::to_value(stamp.unwrap()).unwrap();
        assert_eq!(json["guideline_digest"], Value::from(DIGEST_SCOPED));
        assert_eq!(json["version"], Value::from(2));
    }

    #[test]
    fn stamp_degrades_to_none_without_guideline_or_workspace() {
        let guideline = scoped_guideline();
        assert_eq!(resolve_guidance_stamp(None, "ws-fixture"), None);
        assert_eq!(resolve_guidance_stamp(Some(&guideline), ""), None);
    }

    // --- CurationGuidelineStore (mirrors Python CurationGuidelineStore) ----

    /// The exact file Python ``CurationGuidelineStore.write`` produces for
    /// workspace ``ws-a`` (frozen from ``build_curation_guideline`` with
    /// ``updated_at_ms=1700000000000``; note the explicit nulls Python's
    /// ``model_dump(mode="json")`` emits).
    const PYTHON_WRITTEN_FILE: &str = r#"{"curation_guideline": null, "extraction_guideline": null, "guideline": "Prefer process concepts.", "guideline_digest": "sha256:44c2869e6bafe055c2c4dfaa7ed203ab8f6efbb13c634d12be9ea9348ec72802", "orientation_hints": null, "updated_at_ms": 1700000000000, "version": 1, "workspace_id": "ws-a"}"#;

    /// Frozen digest for guideline "Prefer process concepts.", version 1, no
    /// hints (computed by Python ``compute_guideline_digest``).
    const DIGEST_STORE_PLAIN: &str =
        "sha256:44c2869e6bafe055c2c4dfaa7ed203ab8f6efbb13c634d12be9ea9348ec72802";

    /// Frozen digest for the same guideline with ``salience=("process",)``
    /// (computed by Python ``compute_guideline_digest``).
    const DIGEST_STORE_HINTS: &str =
        "sha256:9e91c4c9a81694a2c5aa7e080a2ad44026f733293a39ff9352ff5d99e791a564";

    #[test]
    fn store_path_matches_python_file_name_convention() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        // Mirrors Python _path: <data_dir>/curation/<safe>--<sha256[:16]>.json
        assert_eq!(
            store.path("ws-a"),
            dir.path()
                .join("curation")
                .join("ws-a--4e4ff55271492753.json")
        );
        // Unsafe characters collapse to underscores, capped at 64 chars.
        let safe = store
            .path("ws/a b")
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(safe.starts_with("ws_a_b--"), "got {safe}");
    }

    #[test]
    fn store_reads_python_written_file_with_frozen_digest() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        std::fs::create_dir_all(dir.path().join("curation")).expect("mkdir");
        std::fs::write(store.path("ws-a"), PYTHON_WRITTEN_FILE).expect("write fixture");
        let guideline = store.read("ws-a").expect("python file reads back");
        assert_eq!(guideline.guideline, "Prefer process concepts.");
        assert_eq!(guideline.version, 1);
        assert_eq!(guideline.updated_at_ms, 1_700_000_000_000);
        assert_eq!(guideline.guideline_digest, DIGEST_STORE_PLAIN);
        assert_eq!(guideline.extraction_guideline, None);
        assert_eq!(guideline.curation_guideline, None);
        assert_eq!(guideline.orientation_hints, None);
    }

    #[test]
    fn store_roundtrip_matches_python_frozen_digests() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        let plain = build_curation_guideline(
            "ws-a",
            "Prefer process concepts.",
            None,
            None,
            None,
            1,
            1_700_000_000_000,
        );
        assert_eq!(plain.guideline_digest, DIGEST_STORE_PLAIN);
        store.write(&plain).expect("write plain");
        assert_eq!(store.read("ws-a"), Some(plain));
        let hinted = build_curation_guideline(
            "ws-a",
            "Prefer process concepts.",
            None,
            None,
            Some(OrientationHints {
                salience: vec!["process".to_owned()],
                demote: vec![],
            }),
            1,
            1_700_000_000_000,
        );
        assert_eq!(hinted.guideline_digest, DIGEST_STORE_HINTS);
        store.write(&hinted).expect("overwrite");
        // Overwrite replaces the previous guideline (Python semantics).
        assert_eq!(store.read("ws-a"), Some(hinted));
    }

    #[test]
    fn store_read_returns_none_for_absent_workspace() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        assert_eq!(store.read("ws-absent"), None);
    }

    #[test]
    fn store_read_rejects_foreign_workspace_file() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        std::fs::create_dir_all(dir.path().join("curation")).expect("mkdir");
        std::fs::write(store.path("ws-a"), PYTHON_WRITTEN_FILE).expect("write fixture");
        // Workspace isolation: a file bound to ws-a is never served for ws-b.
        assert_eq!(store.read("ws-b"), None);
    }

    #[test]
    fn store_read_corrupt_file_returns_none() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        std::fs::create_dir_all(dir.path().join("curation")).expect("mkdir");
        std::fs::write(store.path("ws-a"), "{not json").expect("write corrupt");
        assert_eq!(store.read("ws-a"), None);
    }

    #[test]
    fn store_clear_is_idempotent_and_write_rejects_blank_workspace() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let store = CurationGuidelineStore::new(dir.path());
        // Clear before any write is a no-op (Python idempotent clear).
        store.clear("ws-a").expect("clear absent");
        let plain = build_curation_guideline(
            "ws-a",
            "Prefer process concepts.",
            None,
            None,
            None,
            1,
            1_700_000_000_000,
        );
        store.write(&plain).expect("write");
        store.clear("ws-a").expect("clear");
        assert_eq!(store.read("ws-a"), None);
        store.clear("ws-a").expect("clear again");
        let mut blank = plain.clone();
        blank.workspace_id.clear();
        assert!(store.write(&blank).is_err());
    }
}
