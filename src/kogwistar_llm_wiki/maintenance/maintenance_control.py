"""Local, durable controls for the maintenance daemon.

The control file is deliberately app-owned.  The socket is only a low-latency
transport for a process inside the deployment; it is not exposed by REST or
MCP and does not carry database credentials.
"""
from __future__ import annotations

import json
import os
import socket
import threading
import time
from collections.abc import Mapping
from dataclasses import asdict, dataclass, field
from pathlib import Path

from .maintenance_profiles import (
    configured_maintenance_enabled,
    configured_maintenance_profile,
    configured_profile_ladder,
    normalize_budget,
    normalize_profile_ladder,
)

# A request gets one initial maintenance round and at most one durable
# continuation. The stored round counter counts total attempts, not follow-ups.
DEFAULT_REQUEST_FOLLOW_UPS = 1
DEFAULT_REQUEST_MAX_ROUNDS = DEFAULT_REQUEST_FOLLOW_UPS + 1
REQUEST_MAX_ROUNDS_ENV = "LLM_WIKI_MAINTENANCE_DEFAULT_REQUEST_MAX_ROUNDS"
REQUEST_ENABLED_ENV = "LLM_WIKI_MAINTENANCE_REQUEST_ENABLED"
BACKGROUND_ENABLED_ENV = "LLM_WIKI_MAINTENANCE_BACKGROUND_ENABLED"
MULTI_WORKER_ENV = "KOGWISTAR_MAINTENANCE_MULTI_WORKER"
CALL_INTERVAL_ENV = "LLM_WIKI_MAINTENANCE_CALL_INTERVAL_MS"
JOB_COOLDOWN_ENV = "LLM_WIKI_MAINTENANCE_JOB_COOLDOWN_MS"
COMPACTION_ENABLED_ENV = "LLM_WIKI_MAINTENANCE_COMPACTION_ENABLED"
COMPACTION_CONTEXT_THRESHOLD_PCT_ENV = "LLM_WIKI_MAINTENANCE_COMPACTION_CONTEXT_THRESHOLD_PCT"
COMPACTION_SIMILARITY_THRESHOLD_ENV = "LLM_WIKI_MAINTENANCE_COMPACTION_SIMILARITY_THRESHOLD"
COMPACTION_MAX_CLUSTERS_PER_CYCLE_ENV = "LLM_WIKI_MAINTENANCE_COMPACTION_MAX_CLUSTERS_PER_CYCLE"
COMPACTION_SUPERSEDE_MODE_ENV = "LLM_WIKI_MAINTENANCE_COMPACTION_SUPERSEDE_MODE"
BACKGROUND_RECENT_INTEREST_COUNT_ENV = "LLM_WIKI_MAINTENANCE_BACKGROUND_RECENT_INTEREST_COUNT"
BACKGROUND_EXPLORATION_COUNT_ENV = "LLM_WIKI_MAINTENANCE_BACKGROUND_EXPLORATION_COUNT"
ORCHESTRATOR_ENABLED_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_ENABLED"
ORCHESTRATOR_INTERVAL_SECONDS_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_INTERVAL_SECONDS"
ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MAX_TASKS_PER_CYCLE"
ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MIN_PARSE_COVERAGE"
ORCHESTRATOR_RETRIEVAL_LIMIT_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_RETRIEVAL_LIMIT"
ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_RECENT_CHANGE_LIMIT"
ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK"
ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS"
ORCHESTRATOR_OPLOG_PATH_ENV = "LLM_WIKI_MAINTENANCE_ORCHESTRATOR_OPLOG_PATH"

COMPACTION_SUPERSEDE_MODES = ("supersede", "tombstone")
BACKGROUND_PROBE_MODES = ("gaussian", "centroid_jitter", "local_perturbation", "off")


def configured_default_request_max_rounds() -> int:
    """Return the bounded default for requests that omit ``max_rounds``."""
    raw = os.getenv(REQUEST_MAX_ROUNDS_ENV, str(DEFAULT_REQUEST_MAX_ROUNDS)).strip()
    try:
        value = int(raw)
    except ValueError as exc:
        raise ValueError(f"{REQUEST_MAX_ROUNDS_ENV} must be an integer from 1 to 100") from exc
    if not 1 <= value <= 100:
        raise ValueError(f"{REQUEST_MAX_ROUNDS_ENV} must be between 1 and 100")
    return value


def _configured_bool(name: str, default: bool) -> bool:
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    return _bool_value(raw, default=default)


def _configured_int(name: str, default: int) -> int:
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    return _int_value(raw, default=default)


def _configured_float(name: str, default: float) -> float:
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    try:
        return float(raw.strip())
    except ValueError as exc:
        raise ValueError(f"{name} must be a number") from exc


def _configured_str(name: str, default: str) -> str:
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    return raw.strip()


def _bounded_int(value: object, *, name: str, minimum: int, maximum: int) -> int:
    parsed = _int_value(value)
    if not minimum <= parsed <= maximum:
        raise ValueError(f"{name} must be between {minimum} and {maximum}")
    return parsed


def _bounded_float(value: object, *, name: str, minimum: float, maximum: float) -> float:
    try:
        parsed = float(value)  # type: ignore[arg-type]
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be a number") from exc
    if isinstance(value, bool) or not minimum <= parsed <= maximum:
        raise ValueError(f"{name} must be between {minimum} and {maximum}")
    return parsed


def _supersede_mode(value: object, *, default: str) -> str:
    normalized = str(value if value is not None else default).strip().lower()
    if normalized not in COMPACTION_SUPERSEDE_MODES:
        raise ValueError(
            f"compaction_supersede_mode must be one of {COMPACTION_SUPERSEDE_MODES}"
        )
    return normalized


def _mapping_value(source: Mapping[str, object], key: str) -> Mapping[str, object] | None:
    value = source.get(key)
    return value if isinstance(value, Mapping) else None


def _int_value(value: object, default: int = 0) -> int:
    if isinstance(value, bool):
        return default
    if isinstance(value, (int, float, str)):
        return int(value)
    return default


def _bool_value(value: object, *, default: bool) -> bool:
    if value is None:
        return default
    if isinstance(value, bool):
        return value
    normalized = str(value).strip().lower()
    if normalized in {"1", "true", "yes", "on"}:
        return True
    if normalized in {"0", "false", "no", "off"}:
        return False
    raise ValueError(f"invalid boolean value: {value!r}")


def _positive_float_value(value: object, *, name: str) -> float:
    try:
        parsed = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be a positive number of seconds") from exc
    if not parsed > 0:
        raise ValueError(f"{name} must be a positive number of seconds")
    return parsed


def _probe_mode(value: object, *, default: str) -> str:
    normalized = str(value if value is not None else default).strip().lower()
    if normalized not in BACKGROUND_PROBE_MODES:
        raise ValueError(
            f"background_probe_mode must be one of {BACKGROUND_PROBE_MODES}"
        )
    return normalized


def _at_least_one_background_lane(
    *,
    recent_interest_count: int,
    exploration_count: int,
    wip_count: int,
) -> None:
    if recent_interest_count == 0 and exploration_count == 0 and wip_count == 0:
        raise ValueError(
            "at least one background lane must be enabled: "
            "background_recent_interest_count, background_exploration_count, "
            "or background_wip_count must be positive"
        )


def _multi_worker_socket_path(root: Path) -> Path:
    """Choose an instance-specific socket only for scaled deployments."""

    if not _configured_bool(MULTI_WORKER_ENV, False):
        return root / "maintenance.sock"
    hostname = socket.gethostname().strip() or "worker"
    safe_hostname = "".join(
        character if character.isalnum() or character in {"-", "_"} else "_"
        for character in hostname
    )
    return root / f"maintenance-{safe_hostname}.sock"


@dataclass(frozen=True, slots=True)
class MaintenanceControlState:
    request_enabled: bool = True
    background_enabled: bool = False
    maintenance_call_interval_ms: int = 0
    maintenance_job_cooldown_ms: int = 0
    # Self-compaction knobs (ADR: doc/adr_self_compaction_maintenance.md).
    # Off by default; every knob is hot-reloadable through control.json.
    compaction_enabled: bool = False
    compaction_context_threshold_pct: int = 85
    compaction_similarity_threshold: float = 0.82
    compaction_max_clusters_per_cycle: int = 3
    compaction_supersede_mode: str = "supersede"
    # Background candidate mix: recent-interest vs seeded exploration counts.
    # The 6/6 defaults preserve the historical fixed split.
    background_recent_interest_count: int = 6
    background_exploration_count: int = 6
    background_wip_count: int = 2
    background_topic_max_turns: int = 3
    background_neighbor_count: int = 4
    background_review_cooldown_hours: int = 24
    background_interest_half_life_hours: int = 24
    background_probe_mode: str = "gaussian"
    # Orchestrator triage knobs (ADR: doc/adr_maintenance_orchestrator_triage.md).
    # Off by default; every knob is hot-reloadable through control.json.
    orchestrator_enabled: bool = False
    orchestrator_interval_seconds: float = 900.0
    orchestrator_max_tasks_per_cycle: int = 5
    orchestrator_min_parse_coverage: float = 0.6
    orchestrator_retrieval_limit: int = 50
    orchestrator_recent_change_limit: int = 200
    orchestrator_max_llm_calls_per_task: int = 8
    orchestrator_task_time_limit_seconds: float = 600.0
    orchestrator_oplog_path: str | None = None
    # Live-adjustable daemon cadence overrides. ``None`` keeps the value
    # supplied to the daemon constructor.
    poll_interval_seconds: float | None = None
    background_interval_seconds: float | None = None
    # The dataclass default preserves the historical in-process constructor;
    # file/env loading applies the fail-closed deployment default.
    enabled: bool = True
    profile: str = "balanced"
    profile_ladder: list[dict[str, object]] = field(default_factory=list)
    profile_ladder_configured: bool = False
    budget: dict[str, dict[str, float]] = field(default_factory=dict)
    spend: dict[str, dict[str, float]] = field(default_factory=dict)
    deferred_cycle: bool = False
    status_reason: str = "configured"
    updated_at_ms: int = 0
    updated_by: str = "default"

    @classmethod
    def from_mapping(cls, raw: Mapping[str, object] | None) -> MaintenanceControlState:
        raw = raw or {}
        profile = str(raw.get("profile") or configured_maintenance_profile()).strip().lower()
        if profile not in {"high", "balanced", "budgeted", "lite"}:
            raise ValueError(f"invalid maintenance profile: {profile}")
        ladder_levels = (
            normalize_profile_ladder(raw["profile_ladder"])
            if "profile_ladder" in raw
            else configured_profile_ladder()
        )
        background_recent_interest_count = _bounded_int(
            raw.get(
                "background_recent_interest_count",
                _configured_int(BACKGROUND_RECENT_INTEREST_COUNT_ENV, 6),
            ),
            name="background_recent_interest_count",
            minimum=0,
            maximum=50,
        )
        background_exploration_count = _bounded_int(
            raw.get(
                "background_exploration_count",
                _configured_int(BACKGROUND_EXPLORATION_COUNT_ENV, 6),
            ),
            name="background_exploration_count",
            minimum=0,
            maximum=50,
        )
        background_wip_count = _bounded_int(
            raw.get("background_wip_count", 2),
            name="background_wip_count",
            minimum=0,
            maximum=10,
        )
        _at_least_one_background_lane(
            recent_interest_count=background_recent_interest_count,
            exploration_count=background_exploration_count,
            wip_count=background_wip_count,
        )
        return cls(
            request_enabled=_bool_value(
                raw.get("request_enabled"),
                default=_configured_bool(REQUEST_ENABLED_ENV, True),
            ),
            background_enabled=_bool_value(
                raw.get("background_enabled"),
                default=_configured_bool(BACKGROUND_ENABLED_ENV, False),
            ),
            maintenance_call_interval_ms=max(
                0,
                _int_value(
                    raw.get("maintenance_call_interval_ms"),
                    default=_configured_int(CALL_INTERVAL_ENV, 0),
                ),
            ),
            maintenance_job_cooldown_ms=max(
                0,
                _int_value(
                    raw.get("maintenance_job_cooldown_ms"),
                    default=_configured_int(JOB_COOLDOWN_ENV, 0),
                ),
            ),
            compaction_enabled=_bool_value(
                raw.get("compaction_enabled"),
                default=_configured_bool(COMPACTION_ENABLED_ENV, False),
            ),
            compaction_context_threshold_pct=_bounded_int(
                raw.get(
                    "compaction_context_threshold_pct",
                    _configured_int(COMPACTION_CONTEXT_THRESHOLD_PCT_ENV, 85),
                ),
                name="compaction_context_threshold_pct",
                minimum=1,
                maximum=100,
            ),
            compaction_similarity_threshold=_bounded_float(
                raw.get(
                    "compaction_similarity_threshold",
                    _configured_float(COMPACTION_SIMILARITY_THRESHOLD_ENV, 0.82),
                ),
                name="compaction_similarity_threshold",
                minimum=0.0,
                maximum=1.0,
            ),
            compaction_max_clusters_per_cycle=_bounded_int(
                raw.get(
                    "compaction_max_clusters_per_cycle",
                    _configured_int(COMPACTION_MAX_CLUSTERS_PER_CYCLE_ENV, 3),
                ),
                name="compaction_max_clusters_per_cycle",
                minimum=1,
                maximum=20,
            ),
            compaction_supersede_mode=_supersede_mode(
                raw.get("compaction_supersede_mode"),
                default=_configured_str(COMPACTION_SUPERSEDE_MODE_ENV, "supersede"),
            ),
            background_recent_interest_count=background_recent_interest_count,
            background_exploration_count=background_exploration_count,
            background_wip_count=background_wip_count,
            background_topic_max_turns=_bounded_int(
                raw.get("background_topic_max_turns", 3),
                name="background_topic_max_turns",
                minimum=1,
                maximum=10,
            ),
            background_neighbor_count=_bounded_int(
                raw.get("background_neighbor_count", 4),
                name="background_neighbor_count",
                minimum=0,
                maximum=20,
            ),
            background_review_cooldown_hours=_bounded_int(
                raw.get("background_review_cooldown_hours", 24),
                name="background_review_cooldown_hours",
                minimum=0,
                maximum=720,
            ),
            background_interest_half_life_hours=_bounded_int(
                raw.get("background_interest_half_life_hours", 24),
                name="background_interest_half_life_hours",
                minimum=1,
                maximum=8760,
            ),
            background_probe_mode=_probe_mode(
                raw.get("background_probe_mode"),
                default="gaussian",
            ),
            orchestrator_enabled=_bool_value(
                raw.get("orchestrator_enabled"),
                default=_configured_bool(ORCHESTRATOR_ENABLED_ENV, False),
            ),
            orchestrator_interval_seconds=_positive_float_value(
                raw.get(
                    "orchestrator_interval_seconds",
                    _configured_float(ORCHESTRATOR_INTERVAL_SECONDS_ENV, 900.0),
                ),
                name="orchestrator_interval_seconds",
            ),
            orchestrator_max_tasks_per_cycle=_bounded_int(
                raw.get(
                    "orchestrator_max_tasks_per_cycle",
                    _configured_int(ORCHESTRATOR_MAX_TASKS_PER_CYCLE_ENV, 5),
                ),
                name="orchestrator_max_tasks_per_cycle",
                minimum=1,
                maximum=50,
            ),
            orchestrator_min_parse_coverage=_bounded_float(
                raw.get(
                    "orchestrator_min_parse_coverage",
                    _configured_float(ORCHESTRATOR_MIN_PARSE_COVERAGE_ENV, 0.6),
                ),
                name="orchestrator_min_parse_coverage",
                minimum=0.0,
                maximum=1.0,
            ),
            orchestrator_retrieval_limit=_bounded_int(
                raw.get(
                    "orchestrator_retrieval_limit",
                    _configured_int(ORCHESTRATOR_RETRIEVAL_LIMIT_ENV, 50),
                ),
                name="orchestrator_retrieval_limit",
                minimum=1,
                maximum=500,
            ),
            orchestrator_recent_change_limit=_bounded_int(
                raw.get(
                    "orchestrator_recent_change_limit",
                    _configured_int(ORCHESTRATOR_RECENT_CHANGE_LIMIT_ENV, 200),
                ),
                name="orchestrator_recent_change_limit",
                minimum=1,
                maximum=2000,
            ),
            orchestrator_max_llm_calls_per_task=_bounded_int(
                raw.get(
                    "orchestrator_max_llm_calls_per_task",
                    _configured_int(ORCHESTRATOR_MAX_LLM_CALLS_PER_TASK_ENV, 8),
                ),
                name="orchestrator_max_llm_calls_per_task",
                minimum=1,
                maximum=100,
            ),
            orchestrator_task_time_limit_seconds=_positive_float_value(
                raw.get(
                    "orchestrator_task_time_limit_seconds",
                    _configured_float(ORCHESTRATOR_TASK_TIME_LIMIT_SECONDS_ENV, 600.0),
                ),
                name="orchestrator_task_time_limit_seconds",
            ),
            orchestrator_oplog_path=(
                str(raw["orchestrator_oplog_path"]).strip()
                if raw.get("orchestrator_oplog_path")
                else (
                    _configured_str(ORCHESTRATOR_OPLOG_PATH_ENV, "").strip() or None
                )
            ),
            poll_interval_seconds=(
                _positive_float_value(
                    raw["poll_interval_seconds"],
                    name="poll_interval_seconds",
                )
                if raw.get("poll_interval_seconds") is not None
                else None
            ),
            background_interval_seconds=(
                _positive_float_value(
                    raw["background_interval_seconds"],
                    name="background_interval_seconds",
                )
                if raw.get("background_interval_seconds") is not None
                else None
            ),
            enabled=_bool_value(raw.get("enabled"), default=configured_maintenance_enabled()),
            profile=profile,
            profile_ladder=[
                {
                    "name": level.name,
                    "provider": level.provider,
                    "model": level.model,
                    "profile": level.profile,
                    "budget": level.budget,
                }
                for level in ladder_levels
            ],
            profile_ladder_configured=bool(raw.get("profile_ladder_configured", "profile_ladder" in raw)),
            budget=normalize_budget(_mapping_value(raw, "budget")),
            spend=normalize_budget(_mapping_value(raw, "spend")),
            deferred_cycle=_bool_value(raw.get("deferred_cycle"), default=False),
            status_reason=str(raw.get("status_reason") or "configured"),
            updated_at_ms=_int_value(raw.get("updated_at_ms")),
            updated_by=str(raw.get("updated_by") or "default"),
        )

    def changed(self, **updates: object) -> MaintenanceControlState:
        values = asdict(self)
        values.update(updates)
        values["updated_at_ms"] = int(time.time() * 1000)
        return MaintenanceControlState.from_mapping(values)


class MaintenanceControl:
    """Thread-safe state plus a Unix socket for local docker-exec control."""

    def __init__(self, data_dir: str | os.PathLike[str], *, socket_path: str | None = None) -> None:
        self.root = Path(data_dir) / "maintenance"
        self.path = self.root / "control.json"
        self.socket_path = Path(socket_path) if socket_path else _multi_worker_socket_path(self.root)
        self._lock = threading.RLock()
        self._state = self._read()
        try:
            self._state_snapshot: bytes | None = self.path.read_bytes()
        except OSError:
            self._state_snapshot = None

    def _read(self) -> MaintenanceControlState:
        try:
            raw = json.loads(self.path.read_text(encoding="utf-8"))
            if not isinstance(raw, dict):
                raise TypeError("maintenance control must be a JSON object")
            return MaintenanceControlState.from_mapping(raw)
        except FileNotFoundError:
            return MaintenanceControlState.from_mapping({})
        except (OSError, ValueError, TypeError, json.JSONDecodeError):
            # A corrupt control file must not silently enable autonomous work.
            return MaintenanceControlState.from_mapping({"enabled": False})

    def get(self) -> MaintenanceControlState:
        with self._lock:
            try:
                snapshot: bytes | None = self.path.read_bytes()
            except OSError:
                snapshot = None
            if snapshot != self._state_snapshot:
                self._state = self._read()
                self._state_snapshot = snapshot
            return self._state

    def update(
        self,
        *,
        request_enabled: object = None,
        background_enabled: object = None,
        maintenance_call_interval_ms: object = None,
        maintenance_job_cooldown_ms: object = None,
        compaction_enabled: object = None,
        compaction_context_threshold_pct: object = None,
        compaction_similarity_threshold: object = None,
        compaction_max_clusters_per_cycle: object = None,
        compaction_supersede_mode: object = None,
        background_recent_interest_count: object = None,
        background_exploration_count: object = None,
        background_wip_count: object = None,
        background_topic_max_turns: object = None,
        background_neighbor_count: object = None,
        background_review_cooldown_hours: object = None,
        background_interest_half_life_hours: object = None,
        background_probe_mode: object = None,
        orchestrator_enabled: object = None,
        orchestrator_interval_seconds: object = None,
        orchestrator_max_tasks_per_cycle: object = None,
        orchestrator_min_parse_coverage: object = None,
        orchestrator_retrieval_limit: object = None,
        orchestrator_recent_change_limit: object = None,
        orchestrator_max_llm_calls_per_task: object = None,
        orchestrator_task_time_limit_seconds: object = None,
        orchestrator_oplog_path: object = None,
        poll_interval_seconds: object = None,
        background_interval_seconds: object = None,
        enabled: object = None,
        profile: object = None,
        profile_ladder: object = None,
        budget: object = None,
        spend: object = None,
        deferred_cycle: object = None,
        status_reason: object = None,
        actor: str = "docker-exec",
        persist: bool = True,
    ) -> MaintenanceControlState:
        with self._lock:
            # A separate CLI process may have changed control.json since this
            # instance last read it. Merge updates against durable state so a
            # later usage/spend write cannot undo an operator mode change.
            current = self.get()
            values: dict[str, object] = {"updated_by": actor}
            if request_enabled is not None:
                values["request_enabled"] = _bool_value(request_enabled, default=current.request_enabled)
            if background_enabled is not None:
                values["background_enabled"] = _bool_value(background_enabled, default=current.background_enabled)
            if maintenance_call_interval_ms is not None:
                values["maintenance_call_interval_ms"] = max(
                    0,
                    _int_value(maintenance_call_interval_ms, default=current.maintenance_call_interval_ms),
                )
            if maintenance_job_cooldown_ms is not None:
                values["maintenance_job_cooldown_ms"] = max(
                    0,
                    _int_value(maintenance_job_cooldown_ms, default=current.maintenance_job_cooldown_ms),
                )
            if compaction_enabled is not None:
                values["compaction_enabled"] = _bool_value(
                    compaction_enabled, default=current.compaction_enabled
                )
            if compaction_context_threshold_pct is not None:
                values["compaction_context_threshold_pct"] = _bounded_int(
                    compaction_context_threshold_pct,
                    name="compaction_context_threshold_pct",
                    minimum=1,
                    maximum=100,
                )
            if compaction_similarity_threshold is not None:
                values["compaction_similarity_threshold"] = _bounded_float(
                    compaction_similarity_threshold,
                    name="compaction_similarity_threshold",
                    minimum=0.0,
                    maximum=1.0,
                )
            if compaction_max_clusters_per_cycle is not None:
                values["compaction_max_clusters_per_cycle"] = _bounded_int(
                    compaction_max_clusters_per_cycle,
                    name="compaction_max_clusters_per_cycle",
                    minimum=1,
                    maximum=20,
                )
            if compaction_supersede_mode is not None:
                values["compaction_supersede_mode"] = _supersede_mode(
                    compaction_supersede_mode, default=current.compaction_supersede_mode
                )
            if background_recent_interest_count is not None:
                values["background_recent_interest_count"] = _bounded_int(
                    background_recent_interest_count,
                    name="background_recent_interest_count",
                    minimum=0,
                    maximum=50,
                )
            if background_exploration_count is not None:
                values["background_exploration_count"] = _bounded_int(
                    background_exploration_count,
                    name="background_exploration_count",
                    minimum=0,
                    maximum=50,
                )
            if background_wip_count is not None:
                values["background_wip_count"] = _bounded_int(
                    background_wip_count,
                    name="background_wip_count",
                    minimum=0,
                    maximum=10,
                )
            if background_topic_max_turns is not None:
                values["background_topic_max_turns"] = _bounded_int(
                    background_topic_max_turns,
                    name="background_topic_max_turns",
                    minimum=1,
                    maximum=10,
                )
            if background_neighbor_count is not None:
                values["background_neighbor_count"] = _bounded_int(
                    background_neighbor_count,
                    name="background_neighbor_count",
                    minimum=0,
                    maximum=20,
                )
            if background_review_cooldown_hours is not None:
                values["background_review_cooldown_hours"] = _bounded_int(
                    background_review_cooldown_hours,
                    name="background_review_cooldown_hours",
                    minimum=0,
                    maximum=720,
                )
            if background_interest_half_life_hours is not None:
                values["background_interest_half_life_hours"] = _bounded_int(
                    background_interest_half_life_hours,
                    name="background_interest_half_life_hours",
                    minimum=1,
                    maximum=8760,
                )
            if background_probe_mode is not None:
                values["background_probe_mode"] = _probe_mode(
                    background_probe_mode,
                    default=current.background_probe_mode,
                )
            if orchestrator_enabled is not None:
                values["orchestrator_enabled"] = _bool_value(
                    orchestrator_enabled, default=current.orchestrator_enabled
                )
            if orchestrator_interval_seconds is not None:
                values["orchestrator_interval_seconds"] = _positive_float_value(
                    orchestrator_interval_seconds, name="orchestrator_interval_seconds"
                )
            if orchestrator_max_tasks_per_cycle is not None:
                values["orchestrator_max_tasks_per_cycle"] = _bounded_int(
                    orchestrator_max_tasks_per_cycle,
                    name="orchestrator_max_tasks_per_cycle",
                    minimum=1,
                    maximum=50,
                )
            if orchestrator_min_parse_coverage is not None:
                values["orchestrator_min_parse_coverage"] = _bounded_float(
                    orchestrator_min_parse_coverage,
                    name="orchestrator_min_parse_coverage",
                    minimum=0.0,
                    maximum=1.0,
                )
            if orchestrator_retrieval_limit is not None:
                values["orchestrator_retrieval_limit"] = _bounded_int(
                    orchestrator_retrieval_limit,
                    name="orchestrator_retrieval_limit",
                    minimum=1,
                    maximum=500,
                )
            if orchestrator_recent_change_limit is not None:
                values["orchestrator_recent_change_limit"] = _bounded_int(
                    orchestrator_recent_change_limit,
                    name="orchestrator_recent_change_limit",
                    minimum=1,
                    maximum=2000,
                )
            if orchestrator_max_llm_calls_per_task is not None:
                values["orchestrator_max_llm_calls_per_task"] = _bounded_int(
                    orchestrator_max_llm_calls_per_task,
                    name="orchestrator_max_llm_calls_per_task",
                    minimum=1,
                    maximum=100,
                )
            if orchestrator_task_time_limit_seconds is not None:
                values["orchestrator_task_time_limit_seconds"] = _positive_float_value(
                    orchestrator_task_time_limit_seconds,
                    name="orchestrator_task_time_limit_seconds",
                )
            if orchestrator_oplog_path is not None:
                values["orchestrator_oplog_path"] = (
                    str(orchestrator_oplog_path).strip() or None
                )
            if poll_interval_seconds is not None:
                values["poll_interval_seconds"] = _positive_float_value(
                    poll_interval_seconds, name="poll_interval_seconds"
                )
            if background_interval_seconds is not None:
                values["background_interval_seconds"] = _positive_float_value(
                    background_interval_seconds, name="background_interval_seconds"
                )
            if enabled is not None:
                values["enabled"] = _bool_value(enabled, default=current.enabled)
            if profile is not None:
                values["profile"] = str(profile).strip().lower()
            if profile_ladder is not None:
                values["profile_ladder"] = [
                    {
                        "name": level.name,
                        "provider": level.provider,
                        "model": level.model,
                        "profile": level.profile,
                        "budget": level.budget,
                    }
                    for level in normalize_profile_ladder(profile_ladder)
                ]
                values["profile_ladder_configured"] = True
            if budget is not None:
                if not isinstance(budget, dict):
                    raise ValueError("maintenance budget must be an object")
                values["budget"] = normalize_budget(budget)
            if spend is not None:
                if not isinstance(spend, dict):
                    raise ValueError("maintenance spend must be an object")
                values["spend"] = normalize_budget(spend)
            if deferred_cycle is not None:
                values["deferred_cycle"] = _bool_value(deferred_cycle, default=current.deferred_cycle)
            if status_reason is not None:
                values["status_reason"] = str(status_reason)
            if (
                values.get("background_recent_interest_count") == 0
                and values.get("background_exploration_count") == 0
            ):
                # One update payload must keep at least one interest or
                # exploration lane; a persisted WIP count cannot rescue an
                # update that zeroes both lanes in the same call.
                raise ValueError(
                    "background_recent_interest_count and "
                    "background_exploration_count cannot both be zero "
                    "in one update"
                )
            self._state = current.changed(**values)
            if persist:
                self.root.mkdir(parents=True, exist_ok=True)
                temporary = self.path.with_suffix(".tmp")
                temporary.write_text(json.dumps(asdict(self._state), sort_keys=True) + "\n", encoding="utf-8")
                temporary.replace(self.path)
                try:
                    self._state_snapshot = self.path.read_bytes()
                except OSError:
                    self._state_snapshot = None
            return self._state

    def serve(self, stop_event: threading.Event) -> threading.Thread:
        """Start a short JSON-lines control server and return its daemon thread.

        When the socket can bind, it is bound and listening before this
        method returns, so a caller may connect as soon as it receives the
        thread; there is no window where the socket file exists but
        ``listen()`` has not run yet (that race surfaced as
        ``ConnectionRefusedError`` on loaded CI hosts). A control socket
        that cannot bind (a host without ``AF_UNIX``, or an ``AF_UNIX`` path
        limit exceeded by a deep data dir) keeps the daemon's degraded
        behavior: ``serve()`` still returns a daemon thread, and callers
        such as ``send_control_command`` fall back to durable state.
        """
        self.root.mkdir(parents=True, exist_ok=True)
        try:
            self.socket_path.unlink()
        except FileNotFoundError:
            pass

        unix_family = getattr(socket, "AF_UNIX", None)
        server: socket.socket | None = None
        if isinstance(unix_family, int):
            try:
                server = socket.socket(unix_family, socket.SOCK_STREAM)
                server.bind(str(self.socket_path))
                os.chmod(self.socket_path, 0o600)
                server.listen(4)
            except OSError:
                # Never crash the daemon over the control socket; the durable
                # state fallback in send_control_command covers this.
                if server is not None:
                    server.close()
                try:
                    self.socket_path.unlink()
                except FileNotFoundError:
                    pass
                server = None

        if server is None:
            def _no_control_server() -> None:
                return None

            thread = threading.Thread(
                target=_no_control_server, name="maintenance-control", daemon=True
            )
            thread.start()
            return thread

        server.settimeout(0.5)

        def run() -> None:
            try:
                while not stop_event.is_set():
                    try:
                        connection, _ = server.accept()
                    except TimeoutError:
                        continue
                    with connection:
                        try:
                            connection.settimeout(2.0)
                            request = json.loads(connection.recv(8192).decode("utf-8"))
                            response = self._handle_request(request)
                        except (OSError, ValueError, TypeError, json.JSONDecodeError) as exc:
                            response = {"ok": False, "error": f"{type(exc).__name__}: {exc}"}
                        try:
                            connection.sendall((json.dumps(response) + "\n").encode("utf-8"))
                        except OSError:
                            # A client may disconnect while a malformed or
                            # incomplete request is being handled. Keep the
                            # daemon's control listener alive for later calls.
                            continue
            finally:
                server.close()
                try:
                    self.socket_path.unlink()
                except FileNotFoundError:
                    pass

        thread = threading.Thread(target=run, name="maintenance-control", daemon=True)
        thread.start()
        return thread

    def _handle_request(self, request: Mapping[str, object]) -> dict[str, object]:
        """Apply one decoded control request and return its response payload."""

        if request.get("status"):
            return {"ok": True, **asdict(self.get())}
        result = self.update(
            request_enabled=request.get("request_enabled"),
            background_enabled=request.get("background_enabled"),
            maintenance_call_interval_ms=request.get("maintenance_call_interval_ms"),
            maintenance_job_cooldown_ms=request.get("maintenance_job_cooldown_ms"),
            compaction_enabled=request.get("compaction_enabled"),
            compaction_context_threshold_pct=request.get("compaction_context_threshold_pct"),
            compaction_similarity_threshold=request.get("compaction_similarity_threshold"),
            compaction_max_clusters_per_cycle=request.get("compaction_max_clusters_per_cycle"),
            compaction_supersede_mode=request.get("compaction_supersede_mode"),
            background_recent_interest_count=request.get("background_recent_interest_count"),
            background_exploration_count=request.get("background_exploration_count"),
            background_wip_count=request.get("background_wip_count"),
            background_topic_max_turns=request.get("background_topic_max_turns"),
            background_neighbor_count=request.get("background_neighbor_count"),
            background_review_cooldown_hours=request.get("background_review_cooldown_hours"),
            background_interest_half_life_hours=request.get("background_interest_half_life_hours"),
            background_probe_mode=request.get("background_probe_mode"),
            orchestrator_enabled=request.get("orchestrator_enabled"),
            orchestrator_interval_seconds=request.get("orchestrator_interval_seconds"),
            orchestrator_max_tasks_per_cycle=request.get("orchestrator_max_tasks_per_cycle"),
            orchestrator_min_parse_coverage=request.get("orchestrator_min_parse_coverage"),
            orchestrator_retrieval_limit=request.get("orchestrator_retrieval_limit"),
            orchestrator_recent_change_limit=request.get("orchestrator_recent_change_limit"),
            orchestrator_max_llm_calls_per_task=request.get("orchestrator_max_llm_calls_per_task"),
            orchestrator_task_time_limit_seconds=request.get("orchestrator_task_time_limit_seconds"),
            orchestrator_oplog_path=request.get("orchestrator_oplog_path"),
            poll_interval_seconds=request.get("poll_interval_seconds"),
            background_interval_seconds=request.get("background_interval_seconds"),
            enabled=request.get("enabled"),
            profile=request.get("profile"),
            profile_ladder=request.get("profile_ladder"),
            budget=request.get("budget"),
            spend=request.get("spend"),
            actor=str(request.get("actor") or "docker-exec"),
            persist=bool(request.get("persist", True)),
        )
        return {"ok": True, **asdict(result)}


def send_control_command(data_dir: str | os.PathLike[str], **command: object) -> dict[str, object]:
    """Send a command to a running daemon, falling back to durable state."""
    control = MaintenanceControl(data_dir)
    payload = {key: value for key, value in command.items() if value is not None}
    try:
        unix_family = getattr(socket, "AF_UNIX", None)
        if not isinstance(unix_family, int):
            raise OSError("Unix-domain sockets are unavailable on this host")
        with socket.socket(unix_family, socket.SOCK_STREAM) as client:
            client.settimeout(2.0)
            client.connect(str(control.socket_path))
            client.sendall((json.dumps(payload) + "\n").encode("utf-8"))
            # The server reads one request until EOF. Half-close the write side
            # so it can parse the command and send the live response instead of
            # waiting forever for more bytes from this client.
            client.shutdown(socket.SHUT_WR)
            return json.loads(client.recv(8192).decode("utf-8"))
    except (OSError, ValueError, TypeError, json.JSONDecodeError):
        if payload.get("status"):
            return {"ok": True, "persisted": True, **asdict(control.get())}
        if payload.get("persist", True) is False:
            return {
                "ok": False,
                "error": "runtime-only control requires the daemon Unix socket; use Docker/Linux or omit --runtime-only",
            }
        state = control.update(
            request_enabled=payload.get("request_enabled"),
            background_enabled=payload.get("background_enabled"),
            maintenance_call_interval_ms=payload.get("maintenance_call_interval_ms"),
            maintenance_job_cooldown_ms=payload.get("maintenance_job_cooldown_ms"),
            compaction_enabled=payload.get("compaction_enabled"),
            compaction_context_threshold_pct=payload.get("compaction_context_threshold_pct"),
            compaction_similarity_threshold=payload.get("compaction_similarity_threshold"),
            compaction_max_clusters_per_cycle=payload.get("compaction_max_clusters_per_cycle"),
            compaction_supersede_mode=payload.get("compaction_supersede_mode"),
            background_recent_interest_count=payload.get("background_recent_interest_count"),
            background_exploration_count=payload.get("background_exploration_count"),
            background_wip_count=payload.get("background_wip_count"),
            background_topic_max_turns=payload.get("background_topic_max_turns"),
            background_neighbor_count=payload.get("background_neighbor_count"),
            background_review_cooldown_hours=payload.get("background_review_cooldown_hours"),
            background_interest_half_life_hours=payload.get("background_interest_half_life_hours"),
            background_probe_mode=payload.get("background_probe_mode"),
            orchestrator_enabled=payload.get("orchestrator_enabled"),
            orchestrator_interval_seconds=payload.get("orchestrator_interval_seconds"),
            orchestrator_max_tasks_per_cycle=payload.get("orchestrator_max_tasks_per_cycle"),
            orchestrator_min_parse_coverage=payload.get("orchestrator_min_parse_coverage"),
            orchestrator_retrieval_limit=payload.get("orchestrator_retrieval_limit"),
            orchestrator_recent_change_limit=payload.get("orchestrator_recent_change_limit"),
            orchestrator_max_llm_calls_per_task=payload.get("orchestrator_max_llm_calls_per_task"),
            orchestrator_task_time_limit_seconds=payload.get("orchestrator_task_time_limit_seconds"),
            orchestrator_oplog_path=payload.get("orchestrator_oplog_path"),
            poll_interval_seconds=payload.get("poll_interval_seconds"),
            background_interval_seconds=payload.get("background_interval_seconds"),
            enabled=payload.get("enabled"),
            profile=payload.get("profile"),
            profile_ladder=payload.get("profile_ladder"),
            budget=payload.get("budget"),
            spend=payload.get("spend"),
            actor=str(payload.get("actor") or "docker-exec"),
            persist=bool(payload.get("persist", True)),
        )
        return {"ok": True, "persisted": True, **asdict(state)}


__all__ = [
    "DEFAULT_REQUEST_FOLLOW_UPS",
    "DEFAULT_REQUEST_MAX_ROUNDS",
    "REQUEST_MAX_ROUNDS_ENV",
    "MaintenanceControl",
    "MaintenanceControlState",
    "BACKGROUND_PROBE_MODES",
    "configured_default_request_max_rounds",
    "send_control_command",
]
