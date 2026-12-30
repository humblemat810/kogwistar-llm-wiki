"""Regression coverage for live-adjustable pacing and daemon interval knobs.

Downstream follow-up: operators should be able to change the rate-limit
knobs of a running maintenance daemon without restarting the container.
These tests freeze the fixes:

1. The daemon control socket server must forward
   ``maintenance_call_interval_ms`` and ``maintenance_job_cooldown_ms``
   (the file fallback already forwarded them; the socket path silently
   dropped them).
2. Long-running ``IngestPipeline`` instances must be able to raise or
   lower ``ingest_call_interval_ms`` at runtime through an explicit
   setter instead of requiring a pipeline rebuild.
3. The daemon ``poll_interval`` and ``background_interval`` must be
   live-overridable through control state, falling back to the
   constructor values when unset.
"""

from __future__ import annotations

from collections import defaultdict
from types import SimpleNamespace

import pytest

import json
import socket
import tempfile
import threading
import time

from kogwistar_llm_wiki import IngestPipeline, IngestPipelineRequest
from kogwistar_llm_wiki.cli import server_commands
from kogwistar_llm_wiki.cli.argument_parser import build_argument_parser
from kogwistar_llm_wiki.daemons.maintenance_daemon import MaintenanceDaemonRuntime
from kogwistar_llm_wiki.maintenance import maintenance_control as control_module
from kogwistar_llm_wiki.maintenance.maintenance_control import (
    MaintenanceControl,
    MaintenanceControlState,
    send_control_command,
)
from kogwistar_llm_wiki.providers import call_pacing


class _FakeTime:
    def __init__(self) -> None:
        self.now = 1000.0
        self.slept: list[float] = []

    def monotonic(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.slept.append(seconds)
        self.now += seconds


# --- Control socket request handling -------------------------------------


def test_socket_request_forwards_maintenance_call_interval_and_cooldown(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    response = control._handle_request(
        {
            "maintenance_call_interval_ms": 5000,
            "maintenance_job_cooldown_ms": 2500,
            "persist": False,
        }
    )
    assert response["ok"] is True
    assert response["maintenance_call_interval_ms"] == 5000
    assert response["maintenance_job_cooldown_ms"] == 2500
    assert control.get().maintenance_call_interval_ms == 5000
    assert control.get().maintenance_job_cooldown_ms == 2500


def test_socket_request_forwards_live_interval_seconds(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    response = control._handle_request(
        {
            "poll_interval_seconds": 3.5,
            "background_interval_seconds": 120.0,
            "persist": False,
        }
    )
    assert response["ok"] is True
    assert response["poll_interval_seconds"] == pytest.approx(3.5)
    assert response["background_interval_seconds"] == pytest.approx(120.0)


def test_socket_request_status_returns_current_state(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    response = control._handle_request({"status": True})
    assert response["ok"] is True
    assert response["enabled"] is control.get().enabled


def test_socket_request_rejects_nonpositive_live_interval(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    with pytest.raises(ValueError):
        control._handle_request({"poll_interval_seconds": 0, "persist": False})


def test_send_control_command_file_fallback_forwards_interval_fields(tmp_path) -> None:
    # No daemon is running, so the socket connect fails and the durable
    # file fallback must carry every interval field.
    result = send_control_command(
        tmp_path,
        maintenance_call_interval_ms=999,
        maintenance_job_cooldown_ms=111,
        poll_interval_seconds=4.0,
        background_interval_seconds=300.0,
    )
    assert result["ok"] is True
    assert result["maintenance_call_interval_ms"] == 999
    assert result["maintenance_job_cooldown_ms"] == 111
    state = MaintenanceControl(tmp_path).get()
    assert state.maintenance_call_interval_ms == 999
    assert state.maintenance_job_cooldown_ms == 111
    assert state.poll_interval_seconds == pytest.approx(4.0)
    assert state.background_interval_seconds == pytest.approx(300.0)


# --- Control socket recv timeout regression --------------------------------


def test_control_socket_recv_timeout_recovers_from_rogue_client(tmp_path) -> None:
    """The control socket server must not hang when a client connects and
    never sends (or never half-closes). The accepted connection needs its own
    recv timeout so a rogue client cannot starve the single accept/recv loop.
    """
    # Use a short socket path: pytest's tmp_path can exceed the AF_UNIX
    # sockaddr_un path limit (~108 bytes on Linux), causing bind() to fail
    # with OSError: AF_UNIX path too long.
    short_sock = tempfile.gettempdir() + "/" + f"ctl_{id(tmp_path)}.sock"
    control = MaintenanceControl(tmp_path, socket_path=short_sock)
    if not isinstance(getattr(socket, "AF_UNIX", None), int):
        pytest.skip("AF_UNIX sockets are unavailable on this host")
    stop_event = threading.Event()
    server_thread = control.serve(stop_event)
    try:
        deadline = time.time() + 5.0
        while not control.socket_path.exists():
            if time.time() > deadline:
                raise AssertionError("control socket never appeared")
            time.sleep(0.05)

        # Rogue client: connects and holds the connection open without sending
        # anything. Without a recv timeout on the accepted connection, the
        # server blocks here forever and can never accept another client.
        rogue = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        rogue.settimeout(2.0)
        rogue.connect(str(control.socket_path))
        # Intentionally: no sendall, no shutdown — hold the connection open.

        # Normal client: a status command. It must get a response even though
        # the rogue connection is holding the server's recv.
        good = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        good.settimeout(3.0)
        good.connect(str(control.socket_path))
        good.sendall(b'{"status": true}\n')
        good.shutdown(socket.SHUT_WR)
        response = good.recv(8192)
        good.close()
        payload = json.loads(response)
        assert payload["ok"] is True

        rogue.close()
    finally:
        stop_event.set()
        server_thread.join(timeout=5.0)


def _start_control_server(tmp_path) -> tuple[MaintenanceControl, threading.Event, threading.Thread]:
    short_sock = tempfile.gettempdir() + "/" + f"ctl_{id(tmp_path)}.sock"
    control = MaintenanceControl(tmp_path, socket_path=short_sock)
    if not isinstance(getattr(socket, "AF_UNIX", None), int):
        pytest.skip("AF_UNIX sockets are unavailable on this host")
    stop_event = threading.Event()
    server_thread = control.serve(stop_event)
    deadline = time.time() + 5.0
    while not control.socket_path.exists():
        if time.time() > deadline:
            raise AssertionError("control socket never appeared")
        time.sleep(0.05)
    return control, stop_event, server_thread


def _good_status_response(control: MaintenanceControl) -> dict:
    good = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    good.settimeout(3.0)
    good.connect(str(control.socket_path))
    good.sendall(b'{"status": true}\n')
    good.shutdown(socket.SHUT_WR)
    response = good.recv(8192)
    good.close()
    return json.loads(response)


def test_control_socket_recovers_after_multiple_rogue_clients(tmp_path) -> None:
    """The control server must stay alive across several successive rogue clients
    that connect and never send, not just recover once.
    """
    control, stop_event, server_thread = _start_control_server(tmp_path)
    try:
        for _ in range(3):
            rogue = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            rogue.settimeout(2.0)
            rogue.connect(str(control.socket_path))
            rogue.close()

        payload = _good_status_response(control)
        assert payload["ok"] is True
    finally:
        stop_event.set()
        server_thread.join(timeout=5.0)


def test_control_socket_recovers_after_partial_then_silent_rogue(tmp_path) -> None:
    """A slowloris-style rogue that sends a partial request then goes silent must
    not starve the single accept/recv loop; a later good client must still respond.
    """
    control, stop_event, server_thread = _start_control_server(tmp_path)
    try:
        rogue = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        rogue.settimeout(2.0)
        rogue.connect(str(control.socket_path))
        rogue.sendall(b'{"status": tru')  # incomplete JSON, then silence
        # Let the recv timeout fire so the server errors and releases this client.
        time.sleep(3.0)
        rogue.close()

        payload = _good_status_response(control)
        assert payload["ok"] is True
    finally:
        stop_event.set()
        server_thread.join(timeout=5.0)


# --- Live ingest call interval -------------------------------------------


def _layered_request() -> IngestPipelineRequest:
    return IngestPipelineRequest(
        workspace_id="demo",
        source_uri="file:///contracts/acme.txt",
        title="Acme Contract",
        raw_text="Acme shall pay within 30 days.",
        parser_mode="openai",
        parser_lane="workflow_layered",
        llm_provider="azure_openai",
        llm_model="gpt4o",
    )


def _fake_layered_parse(captured: dict[str, object]):
    def fake_run_workflow_layered_parse(**kwargs):
        captured.update(kwargs)
        return SimpleNamespace(
            semantic_tree=SimpleNamespace(title=kwargs["title"]),
            graph_payload={"nodes": [], "edges": []},
            evaluation={"basic_sense_verdict": "good"},
            diagnostics={"parser_lane": "workflow_layered"},
            usage_summary={},
            usage_events=[],
            layer_log=[],
            parse_session={"mode": "workflow_layered"},
        )

    return fake_run_workflow_layered_parse


def test_ingest_pipeline_set_interval_creates_pacer_after_construction(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)
    pipeline = IngestPipeline(namespace_engines)
    assert pipeline._ingest_provider_call_pacer is None

    pipeline.set_ingest_call_interval_ms(250)

    pacer = pipeline._ingest_provider_call_pacer
    assert pacer is not None
    pacer.enforce()
    pacer.enforce()
    assert fake.slept == [pytest.approx(0.25)]
    assert pipeline.ingest_call_interval_ms == 250


def test_ingest_pipeline_set_interval_updates_existing_pacer(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)
    pipeline = IngestPipeline(namespace_engines, ingest_call_interval_ms=250)

    pipeline.set_ingest_call_interval_ms(500)

    pacer = pipeline._ingest_provider_call_pacer
    assert pacer is not None
    pacer.enforce()
    pacer.enforce()
    assert fake.slept == [pytest.approx(0.5)]


def test_ingest_pipeline_set_interval_to_zero_disables_pacing(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    fake = _FakeTime()
    monkeypatch.setattr(call_pacing, "time", fake)
    pipeline = IngestPipeline(namespace_engines, ingest_call_interval_ms=250)

    pipeline.set_ingest_call_interval_ms(0)

    pacer = pipeline._ingest_provider_call_pacer
    assert pacer is not None
    pacer.enforce()
    pacer.enforce()
    assert fake.slept == []
    assert pipeline.ingest_call_interval_ms == 0


def test_ingest_pipeline_explicit_gate_takes_precedence_over_set_interval(
    namespace_engines,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    captured: dict[str, object] = {}
    monkeypatch.setattr(
        "kogwistar_llm_wiki.ingest_pipeline.run_workflow_layered_parse",
        _fake_layered_parse(captured),
    )
    explicit_calls: list[int] = []
    pipeline = IngestPipeline(
        namespace_engines,
        provider_call_gate=lambda: explicit_calls.append(1),
    )

    pipeline.set_ingest_call_interval_ms(300)
    pipeline.parse_source(request=_layered_request(), source_document_id="doc-1")

    gate = captured.get("provider_call_gate")
    assert callable(gate)
    gate()
    assert explicit_calls == [1]
    assert pipeline._ingest_provider_call_pacer is None


# --- Live daemon interval overrides ---------------------------------------


def test_control_state_parses_live_interval_seconds_fields() -> None:
    state = MaintenanceControlState.from_mapping({})
    assert state.poll_interval_seconds is None
    assert state.background_interval_seconds is None

    state = MaintenanceControlState.from_mapping(
        {"poll_interval_seconds": "5", "background_interval_seconds": 900.0}
    )
    assert state.poll_interval_seconds == pytest.approx(5.0)
    assert state.background_interval_seconds == pytest.approx(900.0)


def test_control_update_persists_live_interval_seconds_fields(tmp_path) -> None:
    control = MaintenanceControl(tmp_path)
    state = control.update(
        poll_interval_seconds=2.5,
        background_interval_seconds=60.0,
        actor="test",
    )
    assert state.poll_interval_seconds == pytest.approx(2.5)
    assert state.background_interval_seconds == pytest.approx(60.0)

    reloaded = MaintenanceControl(tmp_path).get()
    assert reloaded.poll_interval_seconds == pytest.approx(2.5)
    assert reloaded.background_interval_seconds == pytest.approx(60.0)


def test_daemon_applies_live_interval_overrides() -> None:
    runtime = MaintenanceDaemonRuntime.__new__(MaintenanceDaemonRuntime)
    runtime.poll_interval = 10.0
    runtime.background_interval = 600.0
    runtime.control_state = MaintenanceControlState(
        poll_interval_seconds=3.5,
        background_interval_seconds=120.0,
    )

    runtime._apply_interval_overrides()

    assert runtime.poll_interval == pytest.approx(3.5)
    assert runtime.background_interval == pytest.approx(120.0)


def test_daemon_live_interval_overrides_default_to_constructor_values() -> None:
    runtime = MaintenanceDaemonRuntime.__new__(MaintenanceDaemonRuntime)
    runtime.poll_interval = 10.0
    runtime.background_interval = 600.0
    runtime.control_state = MaintenanceControlState()

    runtime._apply_interval_overrides()

    assert runtime.poll_interval == 10.0
    assert runtime.background_interval == 600.0


# --- CLI wiring ------------------------------------------------------------


def test_cli_maintenance_control_exposes_live_interval_flags(tmp_path) -> None:
    parser = build_argument_parser(defaultdict(lambda: lambda args: None))
    subparsers_action = next(
        action
        for action in parser._subparsers._group_actions
        if hasattr(action, "choices")
    )
    daemon_parser = subparsers_action.choices["daemon"]
    daemon_sub_action = next(
        action for action in daemon_parser._subparsers._group_actions if hasattr(action, "choices")
    )
    control_parser = daemon_sub_action.choices["maintenance-control"]
    assert "--poll-interval-seconds" in control_parser.format_help()
    assert "--background-interval-seconds" in control_parser.format_help()

    args = parser.parse_args(
        [
            "--data-dir",
            str(tmp_path),
            "daemon",
            "maintenance-control",
            "--poll-interval-seconds",
            "3.5",
            "--background-interval-seconds",
            "90",
        ]
    )
    assert args.poll_interval_seconds == pytest.approx(3.5)
    assert args.background_interval_seconds == pytest.approx(90.0)


def test_maintenance_control_handler_forwards_live_interval_flags(
    tmp_path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    captured: dict[str, object] = {}

    def fake_send(data_dir, **command):
        captured.update({"data_dir": data_dir, **command})
        return {"ok": True, "persisted": True}

    monkeypatch.setattr(control_module, "send_control_command", fake_send)
    args = SimpleNamespace(
        status=False,
        budget_json=None,
        profile_ladder_json=None,
        clear_budget=False,
        data_dir=str(tmp_path),
        request_enabled=None,
        background_enabled=None,
        enabled=None,
        profile=None,
        runtime_only=False,
        maintenance_call_interval_ms=None,
        maintenance_job_cooldown_ms=None,
        poll_interval_seconds=7.0,
        background_interval_seconds=120.0,
        daily_tokens=None,
        daily_input_tokens=None,
        daily_output_tokens=None,
        daily_money=None,
        weekly_tokens=None,
        weekly_input_tokens=None,
        weekly_output_tokens=None,
        weekly_money=None,
        monthly_tokens=None,
        monthly_input_tokens=None,
        monthly_output_tokens=None,
        monthly_money=None,
    )
    server_commands.maintenance_control(args)
    assert captured["poll_interval_seconds"] == pytest.approx(7.0)
    assert captured["background_interval_seconds"] == pytest.approx(120.0)
