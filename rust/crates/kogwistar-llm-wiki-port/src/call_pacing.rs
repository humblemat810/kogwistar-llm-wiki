//! Minimum-interval pacing primitives shared by native and browser paths.
//!
//! The Python product throttles provider calls with ``maintenance_call_interval_ms``
//! (``src/kogwistar_llm_wiki/providers/call_pacing.py``) and spaces maintenance jobs
//! with ``maintenance_job_cooldown_ms`` (the claim-batch cooldown in
//! ``src/kogwistar_llm_wiki/worker.py``). Browsers cannot ``time.sleep`` or block a
//! worker thread, so the decision logic is separated from the waiting: callers pass
//! their own monotonic clock to ``IntervalGate::enforce_at`` and act on the wait it
//! returns. Native builds add a blocking ``enforce`` wrapper; browser hosts schedule
//! the wait with their own timer.

/// Shared minimum-interval gate used by the provider call pacer and the
/// maintenance job cooldown.
#[derive(Debug, Clone)]
pub struct IntervalGate {
    interval_ms: i64,
    last_call_ms: Option<i64>,
    debt_carrying: bool,
}

impl IntervalGate {
    /// Gate whose missed waits are carried as debt until they are served.
    ///
    /// Mirrors the Python call pacer: every call guarantees a full ``interval_ms``
    /// from the previously allowed call, and an early re-query still owes the
    /// remainder measured from that allowed slot.
    pub fn new(interval_ms: i64) -> Self {
        Self {
            interval_ms: interval_ms.max(0),
            last_call_ms: None,
            debt_carrying: true,
        }
    }

    /// Gate that measures from the current call, like the Python worker job
    /// cooldown, so a slow cycle never accumulates wait debt.
    pub fn new_job_cooldown(interval_ms: i64) -> Self {
        Self {
            interval_ms: interval_ms.max(0),
            last_call_ms: None,
            debt_carrying: false,
        }
    }

    pub fn interval_ms(&self) -> i64 {
        self.interval_ms
    }

    pub fn set_interval_ms(&mut self, interval_ms: i64) {
        self.interval_ms = interval_ms.max(0);
    }

    /// Returns the wait in milliseconds the caller must observe before the next
    /// call may proceed, then advances the gate using ``now_ms``.
    pub fn enforce_at(&mut self, now_ms: i64) -> i64 {
        let last = match self.last_call_ms {
            None => {
                self.last_call_ms = Some(now_ms);
                return 0;
            }
            Some(last) => last,
        };
        if self.interval_ms == 0 {
            self.last_call_ms = Some(now_ms);
            return 0;
        }
        let earliest = last.saturating_add(self.interval_ms);
        if now_ms >= earliest {
            self.last_call_ms = Some(now_ms);
            return 0;
        }
        if self.debt_carrying {
            self.last_call_ms = Some(earliest);
        } else {
            self.last_call_ms = Some(now_ms);
        }
        earliest - now_ms
    }
}

/// Mirrors ``IntervalProviderCallPacer``: keeps consecutive provider calls at
/// least ``interval_ms`` apart.
#[derive(Debug, Clone)]
pub struct IntervalProviderCallPacer {
    gate: IntervalGate,
}

impl IntervalProviderCallPacer {
    pub fn new(interval_ms: i64) -> Self {
        Self {
            gate: IntervalGate::new(interval_ms),
        }
    }

    pub fn interval_ms(&self) -> i64 {
        self.gate.interval_ms()
    }

    pub fn set_interval_ms(&mut self, interval_ms: i64) {
        self.gate.set_interval_ms(interval_ms);
    }

    /// Returns the wait in milliseconds before the next provider call may proceed.
    pub fn enforce_at(&mut self, now_ms: i64) -> i64 {
        self.gate.enforce_at(now_ms)
    }

    /// Blocks until the next provider call may proceed. Native only; browser hosts
    /// must use ``enforce_at`` with their own timer instead.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn enforce(&mut self) {
        enforce_gate(&mut self.gate);
    }
}

/// Mirrors the maintenance worker claim-batch cooldown: jobs in one batch keep at
/// least ``interval_ms`` apart, measured from the previous job check.
#[derive(Debug, Clone)]
pub struct JobCooldownGate {
    gate: IntervalGate,
}

impl JobCooldownGate {
    pub fn new(interval_ms: i64) -> Self {
        Self {
            gate: IntervalGate::new_job_cooldown(interval_ms),
        }
    }

    pub fn interval_ms(&self) -> i64 {
        self.gate.interval_ms()
    }

    pub fn set_interval_ms(&mut self, interval_ms: i64) {
        self.gate.set_interval_ms(interval_ms);
    }

    /// Returns the wait in milliseconds before the next job may proceed.
    pub fn enforce_at(&mut self, now_ms: i64) -> i64 {
        self.gate.enforce_at(now_ms)
    }

    /// Blocks until the next job may proceed. Native only; browser hosts must use
    /// ``enforce_at`` with their own timer instead.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn enforce(&mut self) {
        enforce_gate(&mut self.gate);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn monotonic_now_ms() -> i64 {
    use std::sync::OnceLock;
    use std::time::Instant;

    static BASE: OnceLock<Instant> = OnceLock::new();
    let base = BASE.get_or_init(Instant::now);
    i64::try_from(base.elapsed().as_millis()).unwrap_or(i64::MAX)
}

#[cfg(not(target_arch = "wasm32"))]
fn enforce_gate(gate: &mut IntervalGate) {
    let wait_ms = gate.enforce_at(monotonic_now_ms());
    if wait_ms > 0 {
        let millis = u64::try_from(wait_ms).unwrap_or(u64::MAX);
        std::thread::sleep(std::time::Duration::from_millis(millis));
    }
}

#[cfg(test)]
mod tests {
    use super::{IntervalGate, IntervalProviderCallPacer, JobCooldownGate};

    #[test]
    fn first_call_arms_gate_without_waiting() {
        let mut gate = IntervalGate::new(100);
        assert_eq!(gate.enforce_at(1_000), 0);
    }

    #[test]
    fn early_call_returns_remaining_interval() {
        let mut gate = IntervalGate::new(100);
        assert_eq!(gate.enforce_at(0), 0);
        assert_eq!(gate.enforce_at(30), 70);
    }

    #[test]
    fn elapsed_interval_needs_no_wait() {
        let mut gate = IntervalGate::new(100);
        gate.enforce_at(0);
        assert_eq!(gate.enforce_at(150), 0);
    }

    #[test]
    fn underslept_wait_keeps_python_pacer_debt() {
        let mut gate = IntervalGate::new(100);
        gate.enforce_at(0);
        assert_eq!(gate.enforce_at(30), 70);
        // The Python pacer measures from the previously allowed call, so an early
        // re-query still owes a full interval from that allowed slot.
        assert_eq!(gate.enforce_at(65), 135);
    }

    #[test]
    fn zero_and_negative_intervals_disable_pacing() {
        let mut gate = IntervalGate::new(0);
        assert_eq!(gate.enforce_at(0), 0);
        assert_eq!(gate.enforce_at(10), 0);
        assert_eq!(gate.enforce_at(20), 0);
        let mut negative = IntervalGate::new(-5);
        assert_eq!(negative.interval_ms(), 0);
        assert_eq!(negative.enforce_at(0), 0);
        assert_eq!(negative.enforce_at(50), 0);
    }

    #[test]
    fn job_cooldown_measures_from_call_not_allowed_slot() {
        let mut cooldown = IntervalGate::new_job_cooldown(100);
        assert_eq!(cooldown.enforce_at(0), 0);
        assert_eq!(cooldown.enforce_at(30), 70);
        // The worker cooldown re-baselines on the check time, so a partial wait
        // does not carry debt into the next cycle (debt-carrying would answer 135).
        assert_eq!(cooldown.enforce_at(65), 65);
    }

    #[test]
    fn provider_call_pacer_wrapper_matches_interval_gate() {
        let mut pacer = IntervalProviderCallPacer::new(50);
        assert_eq!(pacer.interval_ms(), 50);
        assert_eq!(pacer.enforce_at(10), 0);
        assert_eq!(pacer.enforce_at(20), 40);
        pacer.set_interval_ms(0);
        assert_eq!(pacer.enforce_at(100), 0);
    }

    #[test]
    fn job_cooldown_gate_wrapper_disables_when_zero() {
        let mut cooldown = JobCooldownGate::new(0);
        assert_eq!(cooldown.enforce_at(0), 0);
        assert_eq!(cooldown.enforce_at(999), 0);
    }
}
