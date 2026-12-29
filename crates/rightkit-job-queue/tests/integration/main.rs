//! The integration tests of the persistent job layer, built as one test program.

#![allow(clippy::result_large_err)]

#[cfg(feature = "service")]
mod test_programs;

mod ack_race_tests;
mod cancel_signal_tests;
mod claim_scope_tests;
mod delete_reject_tests;
mod e2e_tests;
mod engine_contract_tests;
mod fencing_tests;
mod genright_tests;
mod handler_outcome_tests;
mod held_tests;
mod job_lock_fifo_tests;
mod job_lock_process_tests;
mod job_lock_tests;
mod read_worker;
mod restored_lock_cleanup_tests;
mod restored_open_failure_tests;
mod restored_pool_tests;
mod restored_progress_policy_tests;
mod restored_prune_tests;
mod restored_recovery_tests;
mod restored_resume_sweep_tests;
mod restored_single_flight_tests;
mod restored_terminal_announce_tests;
mod restored_v021_store_tests;
