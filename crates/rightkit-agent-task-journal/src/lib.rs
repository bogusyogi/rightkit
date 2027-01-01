//! The durable agent task journal over `rightkit_job_queue::JobStore`: acceptance, owner epoch
//! fencing, restart recovery, the lifecycle event outbox, device-link request replay and the lane
//! workers. The product (kinds, executors, logging, the event bus, finished-task effects) is behind
//! [`JournalHost`]; the task types are `rightkit-agent-task-contract`'s.
//!
//! Modules
//! * `answer_run`: a question answered with every tool off, over the host's two model routes (feature `cli-run`).
//! * `breaker`: the circuit breaker over run starts.
//! * `work_store`: work links and durable waits in one file.
//! * `owner_question`: a question typed at this computer as a task, and the answers kept in the thread.
//! * `owner_thread`: the owner's thread over the journal database, and the paged task list.
//! * `routes`: one request over the primary and fallback model routes.
//! * `claude_cli`: where the Claude Code CLI is, whether a preset still turns tools off, the widened
//!   `PATH`, the stale-scratch sweep.
//! * `host`: [`JournalHost`], [`KindFacts`], [`Lane`], [`FinishedTask`], [`LogLevel`].
//! * `journal`: [`Journal`], [`RunCtl`], [`RunState`], the task types ([`TaskInput`], [`TaskError`], [`Executor`]),
//!   `worker` ([`JournalService`]) and `resume` ([`ResumeHost`]), the loop that continues tasks whose owner answered.
//! * `link`: the device-link replay row types and SQL.
//! * `schema`: the storage shape, the transition hook, the metadata table and the version check; and,
//!   from schema 3, the shared records (thread, message, task links, claim, effect and the other
//!   replicated collections, each with a rising version and a tombstone), the mandate reservation
//!   rows, the tool-pick rows and the migration back (`rollback_journal`).

#[cfg(feature = "cli-run")]
pub mod agent_cli;
#[cfg(feature = "cli-run")]
pub mod answer_run;
pub mod breaker;
#[cfg(feature = "tool-broker")]
pub mod broker;
#[cfg(feature = "drive-sync")]
mod carrier;
pub mod claude_cli;
pub mod effect_ledger;
mod host;
mod host_link;
mod journal;
mod link;
pub mod owner_question;
pub mod owner_thread;
pub mod parked;
pub mod receipts;
#[cfg(feature = "mesh-sync")]
mod record_store;
mod records;
mod relay;
mod request;
pub mod routes;
#[cfg(feature = "tool-broker")]
pub mod run_gate;
mod schema;
pub mod suite;
#[cfg(feature = "engine-methods")]
pub mod task_methods;
pub mod tool_result;
mod work_store;

#[cfg(feature = "drive-sync")]
pub use carrier::{Carrier, CarrierReport};
pub use host::{FinishedTask, JournalHost, KindFacts, Lane, LogLevel, ToolChoice};
pub use host_link::{Change, MeshError, PeerInfo, PeerTrust, RecordStore};
pub use journal::{
    job_error, AnsweredWait, Executor, Journal, JournalService, ResumeHost, RunCtl, RunState,
    TaskError, TaskInput, MAX_ATTEMPTS, TOPICS,
};
pub use link::{
    LinkEntry, LinkOutcome, LinkRecord, LinkSubmit, DEFAULT_LINK_PRUNE_MARGIN_MS, UNAVAILABLE_CODE,
};
#[cfg(feature = "mesh-sync")]
pub use record_store::{JournalRecordStore, RecordSeal};
pub use records::{
    ClaimGrant, ClaimRequest, ClaimStanding, EffectBegin, EffectBegun, EffectOutcome, OwnerHandoff,
};
pub use relay::{relay_body, relay_expired, run_relay, run_relay_task, verify_relay, RelayRequest};
#[cfg(feature = "link-replay")]
pub use request::check_ask;
pub use request::{
    ask_queue_full, check_request, parse_request_params, request_result, require_on, text_result,
    with_routing, RequestParams,
};
pub use schema::{
    apply_remote, automation_stop, begin_task, changes_since, check_effect_retry, claim_key,
    confirm_claim, effects_for_task, get_claim, get_effect, get_record, get_reservation,
    get_task_links, get_thread, head_seq, held_effects, link_message_task, mandate_spent,
    mark_tool_picks_exported, next_change_seq, now_ms, parse_status, post_message, pulse_name,
    put_claim, put_effect, put_record, put_task_links, put_thread, read_messages, record_tool_pick,
    release_reservation, reserve_mandate, rollback_journal, set_runner, settle_reservation,
    store_name, tombstone_record, tool_picks_unexported, topic_for, ApplyOutcome, AutomationStop,
    ClaimWrite, MandateReserve, NewMessage, PostedMessage, RecordPlace, Reservation,
    ReservationState, StoredRecord, ToolPick, COLLECTION_APPROVAL, COLLECTION_CLAIM,
    COLLECTION_DEVICE, COLLECTION_EFFECT, COLLECTION_GRANT, COLLECTION_HUMAN_REQUEST,
    COLLECTION_INSTRUCTION, COLLECTION_MANDATE, COLLECTION_MESSAGE, COLLECTION_SCHEDULE,
    COLLECTION_TASK, COLLECTION_THREAD, JOURNAL_SCHEMA_VERSION, MAX_RECORD_BODY_BYTES,
    MAX_RECORD_ID_BYTES, SYNC_COLLECTIONS,
};
pub use work_store::{SwitchedWork, WaitRecord, WorkJournal, WorkStore};
