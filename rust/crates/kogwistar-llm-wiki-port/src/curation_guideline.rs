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
}
