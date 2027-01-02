"""Durable maintenance budget and background-selection policy.

The daemon owns lifecycle and polling; this mixin owns persistent budget,
profile-ladder, and background-cycle decisions.
"""

from __future__ import annotations

import hashlib
import json
import logging
import math
import os
import time
from collections.abc import Mapping, Sequence
from typing import TYPE_CHECKING, Protocol, cast

from kogwistar.json_types import JsonValue

from ..configuration.workspace import GraphSpace, WorkspaceNamespaces
from ..maintenance import (
    MaintenanceProfileLadderDecision,
    add_usage,
    budget_fits,
    configured_maintenance_budget,
    configured_prices,
    configured_profile_ladder,
    configured_token_budget_rate,
    next_window_reset,
    reset_expired_spend,
    resolve_profile_ladder,
    select_embedding_exploration,
    select_neighbor_extension,
)
from ..maintenance.maintenance_control import MaintenanceControlState
from ..models import NamespaceEngines
from ..providers.role_config import resolve_maintenance_provider_settings
from ..utils import _temporary_namespace

logger = logging.getLogger(__name__)

JsonObject = dict[str, JsonValue]

if TYPE_CHECKING:
    from ..maintenance.maintenance_control import MaintenanceControl
    from ..worker import MaintenanceWorker

_BACKGROUND_NON_KNOWLEDGE_ENTITY_TYPES = frozenset(
    {
        "maintenance_job",
        "maintenance_assessment",
        "service_health_event",
        "workflow_cancelled",
        "workflow_checkpoint",
        "workflow_completed",
        "workflow_failed",
        "workflow_run",
        "workflow_step",
        "workflow_step_exec",
    }
)
_BACKGROUND_NON_KNOWLEDGE_ID_PREFIXES = (
    "service_health_evt:",
    "wf_ckpt|",
    "wf_run|",
    "wf_step|",
)
_BACKGROUND_NON_KNOWLEDGE_ARTIFACT_KINDS = frozenset(
    {
        "document_group",
        "source_readiness",
        "source_map_seed",
        "source_revision",
        "source_node",
        "source_document",
        "source_page",
        "source_fence",
    }
)
_BACKGROUND_CURATION_STATES = {
    "in_progress": "in_progress",
    "complete": "complete",
    "blocked": "blocked",
    "stalled": "stalled",
}


class _BackgroundNode(Protocol):
    """Graph-node shape required by background candidate selection."""

    metadata: Mapping[str, object]
    embedding: Sequence[float] | None

    def safe_get_id(self) -> str: ...


def _is_background_knowledge_candidate(
    node: _BackgroundNode, workspace_id: str, target_graph_space: str
) -> bool:
    """Exclude operational history, fence nodes, and non-target-graph-space nodes from review."""
    metadata = node.metadata
    if str(metadata.get("workspace_id") or "").strip() != workspace_id:
        return False
    graph_space = str(metadata.get("graph_space") or "").strip().lower()
    if graph_space != target_graph_space.lower():
        return False
    artifact_kind = str(
        metadata.get("artifact_kind")
        or metadata.get("entity_type")
        or ""
    ).strip().lower()
    if artifact_kind in _BACKGROUND_NON_KNOWLEDGE_ARTIFACT_KINDS:
        return False
    entity_type = str(metadata.get("entity_type") or "").strip().lower()
    if entity_type in _BACKGROUND_NON_KNOWLEDGE_ENTITY_TYPES:
        return False
    node_id = str(node.safe_get_id() or "").strip()
    if _bool_metadata(metadata.get("background_review_excluded")):
        return False
    return bool(node_id) and not node_id.startswith(_BACKGROUND_NON_KNOWLEDGE_ID_PREFIXES)


def _bool_metadata(value: object) -> bool:
    if isinstance(value, bool):
        return value
    if isinstance(value, str):
        return value.strip().lower() in {"1", "true", "yes", "on"}
    return False


def _updated_at_ms(node: _BackgroundNode) -> int:
    try:
        return int(str(node.metadata.get("updated_at_ms") or "0").strip() or "0")
    except (TypeError, ValueError):
        return 0


def _curation_state(node: _BackgroundNode) -> str:
    value = str(node.metadata.get("curation_state") or "").strip().lower()
    return _BACKGROUND_CURATION_STATES.get(value, "")


def _interest_score(
    node: _BackgroundNode,
    *,
    now_ms: int,
    half_life_hours: int,
) -> float:
    updated = _updated_at_ms(node)
    age_ms = max(0.0, float(now_ms - updated))
    half_life_ms = max(1.0, float(half_life_hours) * 60.0 * 60.0 * 1000.0)
    return math.exp(-age_ms / half_life_ms)


def _read_review_history(background_state: Mapping[str, object]) -> dict[str, dict[str, object]]:
    raw = background_state.get("review_history")
    if not isinstance(raw, Mapping):
        return {}
    output: dict[str, dict[str, object]] = {}
    for node_id, entry in raw.items():
        if not isinstance(entry, Mapping):
            continue
        output[str(node_id)] = {
            "turns": int(entry.get("turns") or 0),
            "state": str(entry.get("state") or "in_progress"),
            "last_review_at_ms": int(entry.get("last_review_at_ms") or 0),
        }
    return output


def _bounded_background_int(name: str, *, default: int, minimum: int, maximum: int) -> int:
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    try:
        value = int(raw)
    except ValueError:
        logger.warning("Ignoring invalid %s=%r; using %d", name, raw, default)
        return default
    bounded = min(maximum, max(minimum, value))
    if bounded != value:
        logger.warning("Clamped %s=%d to %d", name, value, bounded)
    return bounded


class MaintenanceBudgetMixin:
    """State contract supplied by :class:`MaintenanceDaemonRuntime`."""

    _worker: MaintenanceWorker
    control: MaintenanceControl | None
    control_state: MaintenanceControlState
    engines: NamespaceEngines
    workspace_id: str
    poll_interval: float
    background_interval: float
    _recorded_usage_attempts: set[str]

    def _load_background_state(self) -> JsonObject:
        path = getattr(self, "_background_state_path", None)
        if path is None:
            return {}
        try:
            value = cast(JsonValue, json.loads(path.read_text(encoding="utf-8")))
        except (FileNotFoundError, OSError, TypeError, ValueError):
            return {}
        return value if isinstance(value, dict) else {}

    def _load_budget_state(self) -> JsonObject:
        path = getattr(self, "_budget_state_path", None)
        if path is None:
            return {}
        try:
            value = cast(JsonValue, json.loads(path.read_text(encoding="utf-8")))
        except (FileNotFoundError, OSError, TypeError, ValueError):
            return {}
        return value if isinstance(value, dict) else {}

    def _effective_budget(self, state: MaintenanceControlState) -> dict[str, dict[str, float]]:
        return state.budget or configured_maintenance_budget()

    def _effective_profile_ladder(self, state: MaintenanceControlState) -> list[dict[str, object]]:
        if state.profile_ladder_configured or state.profile_ladder:
            return state.profile_ladder
        return [
            {
                "name": level.name,
                "provider": level.provider,
                "model": level.model,
                "profile": level.profile,
                "budget": level.budget,
            }
            for level in configured_profile_ladder()
        ]

    @staticmethod
    def _profile_estimate() -> dict[str, float]:
        return {"tokens": 1000.0, "input_tokens": 800.0, "output_tokens": 200.0, "money": 0.0}

    def _select_profile_level(self, state: MaintenanceControlState) -> MaintenanceProfileLadderDecision:
        """Select the first affordable level; always rechecks primary for recovery."""
        decision = resolve_profile_ladder(
            enabled=state.enabled,
            requested=state.profile,
            budget=self._effective_budget(state),
            ladder=self._effective_profile_ladder(state),
            ladder_spend=self._budget_state.get("ladder_spend", {}),
            estimate=self._profile_estimate(),
        )
        self._last_profile_reason = decision.reason
        self._active_profile_level = decision.level.name if decision.level else None
        if decision.level is not None:
            self.provider_settings = resolve_maintenance_provider_settings(
                provider=decision.level.provider,
                model=decision.level.model,
                include_provider_chain=False,
            )
            set_provider_settings = getattr(self._worker, "set_provider_settings", None)
            if callable(set_provider_settings):
                set_provider_settings(self.provider_settings)
            else:
                self._worker.provider_settings = self.provider_settings
        return decision

    def _persist_budget_state(self) -> None:
        path = getattr(self, "_budget_state_path", None)
        if path is None:
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(self._budget_state, sort_keys=True) + "\n", encoding="utf-8")
        temporary.replace(path)

    def profile_status(self, state: MaintenanceControlState | None = None) -> dict[str, object]:
        """Return redaction-free operational state for local diagnostics."""
        state = state or self.control_state
        ladder_decision = resolve_profile_ladder(
            enabled=state.enabled,
            requested=state.profile,
            budget=self._effective_budget(state),
            ladder=self._effective_profile_ladder(state),
            ladder_spend=getattr(self, "_budget_state", {}).get("ladder_spend", {}),
            estimate=self._profile_estimate(),
        )
        decision = ladder_decision.profile
        budget_state = getattr(self, "_budget_state", {})
        return {
            "enabled": state.enabled,
            "status_reason": state.status_reason,
            "requested_profile": decision.requested,
            "effective_profile": decision.effective,
            "profile_reason": self._last_profile_reason if self._last_profile_reason != "configured" else decision.reason,
            "request_enabled": state.request_enabled,
            "background_enabled": state.background_enabled,
            "budget": self._effective_budget(state),
            "spend": budget_state.get("spend", {}) or state.spend,
            "next_window_reset": {
                window: next_window_reset(
                    float(budget_state.get("window_started_at", {}).get(window, time.time())),
                    window,
                    mode=os.getenv("LLM_WIKI_MAINTENANCE_BUDGET_WINDOW_MODE", "rolling").strip().lower(),
                )
                for window in self._effective_budget(state)
            },
            "deferred_cycle": state.deferred_cycle,
            "budget_window_mode": os.getenv("LLM_WIKI_MAINTENANCE_BUDGET_WINDOW_MODE", "rolling"),
            "poll_interval_seconds": self._current_poll_interval(),
            "profile_ladder": self._effective_profile_ladder(state),
            "active_profile_level": self._active_profile_level,
            "ladder_spend": budget_state.get("ladder_spend", {}),
        }

    def _current_poll_interval(self) -> float:
        streak = int(getattr(self, "_empty_poll_streak", 0))
        return min(float(self.poll_interval) * (2 ** min(streak, 5)), 300.0)

    def _record_profile_usage(self, attempt_id: str, usage: Mapping[str, float]) -> None:
        """Reconcile measured worker usage into durable window spend."""
        if attempt_id in self._recorded_usage_attempts:
            return
        self._recorded_usage_attempts.add(attempt_id)
        recorded_ids = list(self._budget_state.get("usage_attempt_ids") or [])
        recorded_ids.append(attempt_id)
        self._budget_state["usage_attempt_ids"] = recorded_ids[-2048:]
        self._refresh_budget_state(time.time())
        current_spend = self._budget_state.get("spend", {}) or self.control_state.spend
        updated_spend = add_usage(current_spend, usage)
        accumulated = float(self._budget_state.get("accumulated_call_tokens", 0) or 0)
        accumulated += float(usage.get("tokens", 0) or 0)
        self._budget_state.update({"spend": updated_spend, "accumulated_call_tokens": accumulated})
        active_profile_level = getattr(self, "_active_profile_level", None)
        if active_profile_level:
            ladder_spend = self._budget_state.setdefault("ladder_spend", {})
            level_spend = ladder_spend.get(active_profile_level, {})
            ladder_spend[active_profile_level] = add_usage(level_spend, usage)
            ladder_started = self._budget_state.setdefault("ladder_window_started_at", {})
            level_started = ladder_started.setdefault(active_profile_level, {})
            now = time.time()
            for window in ladder_spend[active_profile_level]:
                if isinstance(level_started, dict):
                    level_started.setdefault(window, now)
        self._persist_budget_state()
        if self.control is not None:
            self.control.update(spend=updated_spend, actor="maintenance-worker")

    def _refresh_budget_state(self, now: float) -> None:
        mode = os.getenv("LLM_WIKI_MAINTENANCE_BUDGET_WINDOW_MODE", "rolling").strip().lower()
        budget_state = getattr(self, "_budget_state", {})
        spend, starts = reset_expired_spend(
            budget_state.get("spend", {}),
            budget_state.get("window_started_at", {}),
            now=now,
            mode=mode,
        )
        budget_state["spend"] = spend
        budget_state["window_started_at"] = starts
        self._budget_state = budget_state
        ladder_spend = budget_state.get("ladder_spend", {})
        ladder_started = budget_state.get("ladder_window_started_at", {})
        if isinstance(ladder_spend, Mapping) and isinstance(ladder_started, Mapping):
            refreshed_ladder: dict[str, object] = {}
            refreshed_starts: dict[str, object] = {}
            for level_name, spend in ladder_spend.items():
                if not isinstance(spend, Mapping):
                    continue
                starts = ladder_started.get(level_name, {})
                if not isinstance(starts, Mapping):
                    starts = {}
                refreshed, starts = reset_expired_spend(spend, starts, now=now, mode=mode)
                refreshed_ladder[str(level_name)] = refreshed
                refreshed_starts[str(level_name)] = starts
            budget_state["ladder_spend"] = refreshed_ladder
            budget_state["ladder_window_started_at"] = refreshed_starts
        self._persist_budget_state()

    def _queue_has_work(self) -> bool:
        try:
            jobs = self.engines.conversation.jobs
            namespace = WorkspaceNamespaces(self.workspace_id).maintenance_jobs
            return bool(jobs.list(namespace=namespace, status="PENDING", limit=1))
        except (AttributeError, OSError, RuntimeError, TypeError, ValueError):
            return True

    def _persist_background_state(
        self,
        *,
        cycle_number: int,
        cycle_seed: int,
        selected_ids: set[str],
        now_ms: int,
        review_history: Mapping[str, Mapping[str, object]] | None = None,
    ) -> None:
        path = getattr(self, "_background_state_path", None)
        if path is None:
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        # Merge into the durable file: other writers (for example the
        # orchestrator cadence marker) own keys this cycle must not drop.
        payload: dict[str, object] = dict(self._load_background_state())
        payload.update(
            {
                "cycle_number": int(cycle_number),
                "cycle_seed": int(cycle_seed),
                "last_cycle_at_ms": int(now_ms),
                "recent_selection_watermark": int(now_ms),
                "recent_candidate_ids": sorted(selected_ids),
            }
        )
        if review_history is not None:
            payload["review_history"] = {
                str(node_id): dict(entry)
                for node_id, entry in review_history.items()
            }
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(payload, sort_keys=True) + "\n", encoding="utf-8")
        temporary.replace(path)
        # Keep the in-process copy current so later cycles in the same
        # process observe the history this cycle committed.
        self._background_state = cast(JsonObject, payload)

    def _schedule_background_cycle(self, state: MaintenanceControlState) -> None:
        """Queue one bounded, auditable background pass when the LLM is free."""
        now_ms = int(time.time() * 1000)
        self._refresh_budget_state(now_ms / 1000.0)
        last_cycle_at_ms = int(getattr(self, "_last_background_cycle_at_ms", 0) or 0)
        ladder_decision = self._select_profile_level(state)
        decision = ladder_decision.profile
        self._last_profile_reason = decision.reason
        if not state.background_enabled or decision.effective == "off" or (
            not self._effective_profile_ladder(state) and decision.effective == "lite"
        ) or (
            last_cycle_at_ms and now_ms - last_cycle_at_ms < self.background_interval * 1000
        ):
            return
        selected_budget = (
            ladder_decision.level.budget
            if ladder_decision.level is not None and ladder_decision.level.budget
            else self._effective_budget(state)
        )
        if decision.effective == "budgeted":
            if float(self._budget_state.get("accumulated_call_tokens", 0) or 0) < configured_token_budget_rate():
                self._last_profile_reason = "waiting_for_token_budget_rate"
                return
            if any(
                "money" in metrics
                for metrics in selected_budget.values()
            ) and os.getenv("LLM_WIKI_MAINTENANCE_MODEL_CLASS", "unknown").strip().lower() != "free":
                prices = configured_prices()
                if prices["input"] is None or prices["output"] is None:
                    self._last_profile_reason = "deferred:money_price_unavailable"
                    return
            prices = configured_prices()
            estimated_money = 0.0
            if prices["input"] is not None and prices["output"] is not None:
                estimated_money = (
                    800.0 * prices["input"] + 200.0 * prices["output"]
                ) / 1_000_000.0
            estimate = {
                "tokens": 1000.0,
                "input_tokens": 800.0,
                "output_tokens": 200.0,
                "money": estimated_money,
            }
            fits, reason = budget_fits(
                selected_budget,
                (
                    self._budget_state.get("ladder_spend", {}).get(ladder_decision.level.name, {})
                    if ladder_decision.level is not None
                    else self._budget_state.get("spend", {}) or state.spend
                ),
                estimate,
            )
            if not fits:
                self._last_profile_reason = f"deferred:{reason}"
                return
        jobs = self.engines.conversation.jobs
        active = jobs.list(namespace=WorkspaceNamespaces(self.workspace_id).maintenance_jobs, status="DOING", limit=50)
        queued = jobs.list(namespace=WorkspaceNamespaces(self.workspace_id).maintenance_jobs, status="PENDING", limit=50)
        if active or any(
            str(getattr(job, "payload", {}).get("mode") or "request") != "background"
            for job in queued
        ):
            return
        cycle_number = int(getattr(self, "_cycle_number", 0)) + 1
        seed_material = f"{self.workspace_id}:{cycle_number}".encode()
        cycle_seed = int.from_bytes(hashlib.sha256(seed_material).digest()[:8], "big")
        ns = WorkspaceNamespaces(self.workspace_id)
        nodes: list[_BackgroundNode]
        try:
            with _temporary_namespace(self.engines.kg, ns.curated_kg_space):
                nodes = cast(
                    list[_BackgroundNode],
                    self.engines.kg.read.get_nodes(
                        limit=500,
                        where=ns.scan_filter(GraphSpace.CURATED_KG),
                    ),
                )
        except Exception as exc:
            logger.warning("Background maintenance selection degraded: %s", exc)
            nodes = []
        nodes = [
            node for node in nodes
            if _is_background_knowledge_candidate(
                node, self.workspace_id, GraphSpace.CURATED_KG.value
            )
        ]
        node_by_id = {str(node.safe_get_id()): node for node in nodes if node.safe_get_id()}
        review_history = _read_review_history(getattr(self, "_background_state", {}))
        def _is_stalled(node_id: str) -> bool:
            return str((review_history.get(node_id) or {}).get("state") or "") == "stalled"

        # Rotation is turn-driven: rank least-reviewed first so no single
        # candidate monopolises the review slot. Stalled topics (turn cap
        # exhausted) and complete/blocked stamps are the effective cooldown.
        active_nodes = [
            node
            for node in nodes
            if node.safe_get_id()
            and not _is_stalled(str(node.safe_get_id()))
            and _curation_state(node) not in {"complete", "blocked"}
        ]
        wip_nodes = [
            node for node in active_nodes if _curation_state(node) == "in_progress"
        ]

        def _lane(
            eligible: Sequence[_BackgroundNode],
            *,
            reason: str,
            count: int,
        ) -> list[dict[str, object]]:
            def _key(node: _BackgroundNode) -> tuple[int, int, float, int, str]:
                node_id = str(node.safe_get_id())
                entry = review_history.get(node_id) or {}
                return (
                    int(entry.get("turns") or 0),
                    int(entry.get("last_review_at_ms") or 0),
                    -_interest_score(
                        node,
                        now_ms=now_ms,
                        half_life_hours=state.background_interest_half_life_hours,
                    ),
                    0 if node.metadata.get("source_document_id") else 1,
                    node_id,
                )

            ranked = sorted(eligible, key=_key)
            return [
                {
                    "candidate_id": str(node.safe_get_id()),
                    "reason": reason,
                    "score": _interest_score(
                        node,
                        now_ms=now_ms,
                        half_life_hours=state.background_interest_half_life_hours,
                    ),
                }
                for node in ranked[:count]
            ]

        wip = _lane(
            wip_nodes, reason="wip_continuation", count=state.background_wip_count
        )
        wip_ids = {str(item["candidate_id"]) for item in wip}
        recent = _lane(
            [node for node in active_nodes if str(node.safe_get_id()) not in wip_ids],
            reason="recent_interest",
            count=state.background_recent_interest_count,
        )
        recent_ids = {str(item["candidate_id"]) for item in recent}
        selected_ids = wip_ids | recent_ids
        try:
            edges = list(self.engines.kg.read.get_edges(limit=500))
        except Exception:
            edges = []
        neighbors = [
            item.as_dict()
            for item in select_neighbor_extension(
                sorted(recent_ids),
                nodes,
                edges,
                max_candidates=state.background_neighbor_count,
                excluded_ids=selected_ids,
            )
        ] if state.background_neighbor_count > 0 and recent else []
        selected_ids |= {str(item["candidate_id"]) for item in neighbors}
        anchor_vectors = [
            list(node_by_id[candidate_id].embedding or [])
            for candidate_id in sorted(recent_ids)
            if node_by_id.get(candidate_id) is not None
            and node_by_id[candidate_id].embedding
        ]
        explored, strategy = select_embedding_exploration(
            active_nodes,
            dimension=next(
                (
                    len(node.embedding or [])
                    for node in nodes
                    if node.embedding
                ),
                1,
            ),
            cycle_seed=cycle_seed,
            max_candidates=state.background_exploration_count,
            excluded_ids=selected_ids
            | set(getattr(self, "_recent_background_ids", set())),
            probe_mode=state.background_probe_mode,
            anchor_vectors=anchor_vectors,
        )
        selected = [
            *wip,
            *recent,
            *neighbors,
            *[item.as_dict() for item in explored],
        ]
        if not selected and (
            state.background_recent_interest_count == 0
            and state.background_exploration_count == 0
            and state.background_wip_count == 0
        ):
            # Cold start without embeddings: one structural subject keeps the
            # lane alive until interest signal exists.
            bootstrap = sorted(
                nodes,
                key=lambda node: (
                    -_updated_at_ms(node),
                    0 if node.metadata.get("source_document_id") else 1,
                    str(node.safe_get_id()),
                ),
            )[:1]
            selected = [
                {
                    "candidate_id": str(node.safe_get_id()),
                    "reason": "bootstrap",
                    "score": None,
                }
                for node in bootstrap
            ]
            strategy = "bootstrap_structure_only"
        review_candidate = next(
            (
                item
                for item in selected
                if str(item.get("candidate_id") or "").strip()
            ),
            None,
        )
        if review_candidate is None:
            self._last_profile_reason = "no_reviewable_background_candidate"
            return
        review_subject_id = str(review_candidate["candidate_id"])
        payload = {
            "workspace_id": self.workspace_id,
            "maintenance_kind": "review_maintenance_subject",
            "mode": "background",
            "maintenance_origin": "background",
            "selection_strategy": str(
                "wip_continuation"
                if any(item["reason"] == "wip_continuation" for item in selected)
                else "bootstrap"
                if any(item["reason"] == "bootstrap" for item in selected)
                else "recent_interest_and_embedding_probe"
            ),
            "subject_id": review_subject_id,
            "subject_kind": "node",
            "observation_subject": {
                "kind": "node",
                "subject_id": review_subject_id,
                "namespace": ns.curated_kg_space,
            },
            "observation_token_budget": _bounded_background_int(
                "LLM_WIKI_MAINTENANCE_BACKGROUND_OBSERVATION_TOKEN_BUDGET",
                default=4_000,
                minimum=256,
                maximum=100_000,
            ),
            "observation_neighborhood_count": _bounded_background_int(
                "LLM_WIKI_MAINTENANCE_BACKGROUND_OBSERVATION_NEIGHBORHOOD_COUNT",
                default=64,
                minimum=1,
                maximum=512,
            ),
            "embedding_exploration": {
                "profile": os.environ.get("KOGWISTAR_LLM_WIKI_EMBED_PROFILE", "unknown"),
                "dimension": len(nodes[0].embedding or []) if nodes else None,
                "probe_seed": cycle_seed,
                "strategy": strategy,
                "candidates": [item.as_dict() for item in explored],
            },
            "candidates": selected,
            "candidate_exclusions": sorted(selected_ids),
            "recent_selection_watermark": int(time.time() * 1000),
            "stop_reason": None,
            "maintenance_round": 0,
            "maintenance_max_rounds": 2,
            "budgets": {"max_steps": 2, "max_llm_calls": 2},
        }
        selected_ids = {
            str(item["candidate_id"])
            for item in selected
            if str(item.get("candidate_id") or "").strip()
        }
        selected_node_id = str(review_candidate["candidate_id"])
        history_entry = dict(review_history.get(selected_node_id) or {})
        history_entry["turns"] = int(history_entry.get("turns") or 0) + 1
        history_entry["state"] = (
            "stalled"
            if int(history_entry["turns"]) >= int(state.background_topic_max_turns)
            else "in_progress"
        )
        history_entry["last_review_at_ms"] = now_ms
        review_history[selected_node_id] = history_entry
        # Reserve the cycle before queueing. A crash may skip a cycle, but it
        # can never reuse a previously committed seed or job identity.
        self._persist_background_state(
            cycle_number=cycle_number,
            cycle_seed=cycle_seed,
            selected_ids=selected_ids,
            now_ms=now_ms,
            review_history=review_history,
        )
        self._cycle_number = cycle_number
        self._last_background_cycle_at_ms = now_ms
        self._recent_background_ids = selected_ids
        job_id = f"background-maintenance:{self.workspace_id}:{cycle_number}"
        jobs.enqueue(
            job_id=job_id,
            namespace=ns.maintenance_jobs,
            entity_kind="maintenance_cycle",
            entity_id=job_id,
            job_kind="maintenance_job:review",
            payload=payload,
            max_retries=1,
        )
        if decision.effective == "budgeted":
            self._budget_state["accumulated_call_tokens"] = max(
                0.0,
                float(self._budget_state.get("accumulated_call_tokens", 0) or 0)
                - configured_token_budget_rate(),
            )
            self._persist_budget_state()
        self._worker._emit_trace(
            "maintenance_background_cycle_scheduled",
            workspace_id=self.workspace_id,
            cycle_number=cycle_number,
            # OpenTelemetry integer attributes are signed 64-bit values;
            # retain the full deterministic seed in metadata while emitting
            # it as a string so high-bit seeds remain exportable.
            cycle_seed=str(cycle_seed),
            selected_count=len(selected),
            exploration_strategy=strategy,
            maintenance_profile=decision.effective,
        )
