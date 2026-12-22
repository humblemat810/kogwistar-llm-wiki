"""Minimum-interval pacing for provider calls on parse-heavy paths.

The maintenance worker throttles cross-link/review provider calls with
``maintenance_call_interval_ms``. Layered parses and ingest runs issue many
provider calls per job; this module provides the shared pacing primitive so
those paths can honour the same steady-state rate instead of bursting.
"""

from __future__ import annotations

import time
from typing import Callable

ProviderCallGate = Callable[[], None]


class IntervalProviderCallPacer:
    """Sleep so consecutive provider calls keep at least ``interval_ms`` apart."""

    def __init__(self, interval_ms: int) -> None:
        self.interval_ms = max(0, int(interval_ms))
        self._last_call_monotonic: float | None = None

    def enforce(self) -> None:
        last = self._last_call_monotonic
        if self.interval_ms <= 0 or last is None:
            self._last_call_monotonic = time.monotonic()
            return
        elapsed = time.monotonic() - last
        required_gap = self.interval_ms / 1000.0
        if elapsed < required_gap:
            time.sleep(required_gap - elapsed)
        self._last_call_monotonic = time.monotonic()
