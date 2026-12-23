// The completion arbiter contract `finalize_goal` relies on.

#[cfg(test)]
mod finalize_goal_tests {
    use rightkit_agent_orchestration::coding::completion::{CompletionInput, CompletionState};
    use rightkit_agent_orchestration::coding::run_governance::{
        GovernedArbiter, GovernedCompletionInput, RunDomain, RunGovernancePolicy,
        UnbackedVerdict,
    };

    fn unbacked_input(run_id: &str, with_claim: bool) -> GovernedCompletionInput {
        let inner = CompletionInput {
            gds: 1.0,
            verification_present: true,
            jury_consensus: true,
            verification_approved: true,
            escalate: false,
        };
        GovernedCompletionInput::new(RunDomain::new(run_id, "lin-test"), inner)
            .with_typed_mutations(0)
            .with_claim_suggests_done(with_claim)
    }

    #[test]
    fn unbacked_claim_after_policy_cap_is_refused() {
        // The fail-closed property of the arbiter: after the policy's
        // re-enter cap, an unbacked claim is REFUSED — not silently accepted,
        // not silently nudged back. The seam in `finalize_goal` reads this
        // `Refused` verdict and downgrades `Achieved → Unmet`.
        let mut arbiter = GovernedArbiter::new(RunGovernancePolicy {
            max_unbacked_reenter: 2,
            fail_closed_on_unbacked: true,
        });
        let r1 = arbiter.arbitrate(&unbacked_input("run-A", true));
        let r2 = arbiter.arbitrate(&unbacked_input("run-A", true));
        let r3 = arbiter.arbitrate(&unbacked_input("run-A", true));
        assert!(matches!(
            r1.unbacked,
            UnbackedVerdict::Unbacked { attempts: 1, .. }
        ));
        assert!(matches!(
            r2.unbacked,
            UnbackedVerdict::Unbacked { attempts: 2, .. }
        ));
        let refused = match r3.unbacked {
            UnbackedVerdict::Refused { reason, .. } => reason,
            other => panic!("expected Refused, got {other:?}"),
        };
        // The reason names the run so the audit log can find the offender.
        assert!(
            refused.contains("run-A"),
            "refusal must name the run: {refused}"
        );
        assert!(
            refused.contains("unbacked"),
            "refusal must reference the unbacked gate: {refused}"
        );
    }

    #[test]
    fn non_claim_input_is_always_backed() {
        // If the run did NOT claim "done", the arbiter does not gate it —
        // the failure to claim is orthogonal to the unbacked-work gate.
        let mut arbiter = GovernedArbiter::new(RunGovernancePolicy {
            max_unbacked_reenter: 1,
            fail_closed_on_unbacked: true,
        });
        let out = arbiter.arbitrate(&unbacked_input("run-D", false));
        assert_eq!(out.unbacked, UnbackedVerdict::Backed);
    }
}
