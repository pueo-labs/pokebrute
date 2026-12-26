//! Handback evaluation for a local co-player.
//!
//! Correctness uses a caller-supplied clock, not wall time. A shadow
//! recommendation is scored and never becomes buttons. A higher progress
//! score does not earn default control when manual takeover is slower than
//! the idle baseline, or when the candidate misses a deadline.

use crate::control::{Control, Owner};

/// One moment on the correctness clock. Callers advance `tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestClock {
    pub tick: u64,
}

/// Who produced a recommendation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyRole {
    Scripted,
    Shadow,
}

/// A local recommendation. `progress` is a stand-in score, not a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Advice {
    pub progress: i32,
    /// Active-high key mask (A=0..Down=7, R=8, L=9). Ignored when the role is [`PolicyRole::Shadow`].
    pub keys: u16,
}

/// A decision that becomes ready at `ready_at` and is late after `deadline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingDecision {
    pub role: PolicyRole,
    pub epoch: u64,
    pub ready_at: u64,
    pub deadline: u64,
    pub advice: Advice,
}

/// Whether the clock has reached a pending decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// `tick` is still before `ready_at`. Takeover must not wait for it.
    Outstanding,
    /// Ready by the deadline.
    Ready,
    /// Ready only after the deadline. The scripted path is the fallback.
    Late,
}

/// Quality, the keys that may be sent, and whether the deadline won.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecisionReport {
    pub arrival: Arrival,
    /// The score the policy offered. This is not proof it was applied.
    pub offered_progress: i32,
    /// Keys allowed onto the worker. Always zero for shadow and late advice.
    pub applied_keys: u16,
    pub fallback: bool,
}

/// Classify one decision at `now`. This does not touch a worker.
pub fn consider(pending: &PendingDecision, now: u64) -> DecisionReport {
    if now < pending.ready_at {
        return DecisionReport {
            arrival: Arrival::Outstanding,
            offered_progress: pending.advice.progress,
            applied_keys: 0,
            fallback: false,
        };
    }
    if now > pending.deadline {
        return DecisionReport {
            arrival: Arrival::Late,
            offered_progress: pending.advice.progress,
            applied_keys: 0,
            fallback: true,
        };
    }
    let applied_keys = match pending.role {
        PolicyRole::Scripted => pending.advice.keys,
        PolicyRole::Shadow => 0,
    };
    DecisionReport {
        arrival: Arrival::Ready,
        offered_progress: pending.advice.progress,
        applied_keys,
        fallback: false,
    }
}

/// Ticks from the takeover request until manual ownership is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handback {
    pub ticks: u64,
    pub epoch: u64,
}

/// Give the player the controller now. A pending decision is not consulted.
pub fn admit_manual(control: &mut Control, requested_at: u64, now: u64) -> Handback {
    Handback {
        ticks: now.saturating_sub(requested_at),
        epoch: control.transition(Owner::Manual),
    }
}

/// A candidate for default control, scored apart from its handback time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub offered_progress: i32,
    pub handback_ticks: u64,
    pub deadline_misses: u32,
    pub presses_buttons: bool,
}

/// Default control requires the idle handback or better, no missed deadlines,
/// and a policy that is allowed to press buttons. `offered_progress` is not read.
pub fn earns_default_control(baseline_handback_ticks: u64, candidate: Candidate) -> bool {
    candidate.presses_buttons
        && candidate.deadline_misses == 0
        && candidate.handback_ticks <= baseline_handback_ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advice(progress: i32, keys: u16) -> Advice {
        Advice { progress, keys }
    }

    #[test]
    fn shadow_score_never_becomes_buttons() {
        let pending = PendingDecision {
            role: PolicyRole::Shadow,
            epoch: 3,
            ready_at: 5,
            deadline: 9,
            advice: advice(12, 0x01),
        };
        let ready = consider(&pending, 5);
        assert_eq!(ready.arrival, Arrival::Ready);
        assert_eq!(ready.offered_progress, 12);
        assert_eq!(ready.applied_keys, 0);
        assert!(!ready.fallback);

        let scripted = PendingDecision {
            role: PolicyRole::Scripted,
            ..pending
        };
        assert_eq!(consider(&scripted, 5).applied_keys, 0x01);
    }

    #[test]
    fn outstanding_and_late_are_separate_from_quality() {
        let pending = PendingDecision {
            role: PolicyRole::Shadow,
            epoch: 1,
            ready_at: 10,
            deadline: 12,
            advice: advice(4, 0x40),
        };
        let waiting = consider(&pending, 9);
        assert_eq!(waiting.arrival, Arrival::Outstanding);
        assert_eq!(waiting.applied_keys, 0);
        assert!(!waiting.fallback);
        assert_eq!(waiting.offered_progress, 4);

        let late = consider(&pending, 13);
        assert_eq!(late.arrival, Arrival::Late);
        assert!(late.fallback);
        assert_eq!(late.applied_keys, 0);
        assert_eq!(late.offered_progress, 4);
    }

    #[test]
    fn takeover_does_not_wait_and_progress_does_not_buy_control() {
        let mut control = Control::default();
        let agent = control.transition(Owner::Agent);
        assert!(control.accepts(Owner::Agent, agent));
        let idle = admit_manual(&mut control, 20, 20);
        assert_eq!(idle.ticks, 0);
        assert!(!control.accepts(Owner::Agent, agent));
        assert!(control.accepts(Owner::Manual, idle.epoch));

        let mut busy = Control::default();
        busy.transition(Owner::Agent);
        let during = admit_manual(&mut busy, 0, 0);
        assert_eq!(during.ticks, 0);

        let baseline = idle.ticks;
        assert!(earns_default_control(
            baseline,
            Candidate {
                offered_progress: 1,
                handback_ticks: baseline,
                deadline_misses: 0,
                presses_buttons: true,
            }
        ));
        assert!(!earns_default_control(
            baseline,
            Candidate {
                offered_progress: 100,
                handback_ticks: baseline + 40,
                deadline_misses: 0,
                presses_buttons: true,
            }
        ));
        assert!(!earns_default_control(
            baseline,
            Candidate {
                offered_progress: 100,
                handback_ticks: baseline,
                deadline_misses: 1,
                presses_buttons: true,
            }
        ));
        assert!(!earns_default_control(
            baseline,
            Candidate {
                offered_progress: 100,
                handback_ticks: baseline,
                deadline_misses: 0,
                presses_buttons: false,
            }
        ));
    }
}
