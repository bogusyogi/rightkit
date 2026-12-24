# rightkit-agent-task-journal

The durable agent task journal. One `rightkit_job_queue::JobStore` (SQLite, full durability) holds one row per task: the job id is the task id, the submitter's idempotency key is the store's unique `request_id`, and the submitted envelope, kind and params are the row's request. The same database holds the lifecycle event outbox, the schema, owner epoch, admission and publish-cursor metadata, and the device-link request replay memory, all written in the same transactions as the task rows.

- Acceptance: the commit of the `jobs` row with its `task.accepted` event; a repeated idempotency key or utterance resolves to the original task.
- Fencing: an owner epoch per process (bumped at every open) and the job store's per-task `attempt_gen` (bumped at every lease, takeover, retry, recovery and pre-execution cancel); a write from a superseded holder is rejected as `stale_attempt`.
- Restart: a task found `running` from an older epoch becomes `uncertain`, never silently re-run; the host's kind table decides what is retried, settled `failed` (`interrupted`) or left for the owner.
- Workers: four lanes (`Lane`) over one store and one gate, started and stopped by `JournalService`.
- Answers: `JournalService::resume_answered` hands the owner's answers to parked tasks, or asks again for one that ended (`ResumeHost`).
- Questions: `owner_question` posts a typed question as a task and keeps the answers in the thread; `answer_run` (feature `cli-run`) answers one with every tool off (`AnswerHost`).
- Events: published to the host after commit, at-least-once, each payload carrying its `seq`.

The product is the caller's: implement `JournalHost` (logging, event bus, kind table, submit checks, lost-run receipt, finished-task hook) and pass an `Executor`. The task contract types are `rightkit-agent-task-contract`'s.

Schema 3 adds the records the circle shares and two local tables. `pulse_records` holds thread, message, task links, claim, effect and the other replicated collections, each row with a version that only rises, a change number for sync reads and a tombstone that wins; the typed calls (`post_message`, `begin_task`, `put_claim`, `put_effect`, and the rest) run in the caller's transaction, so a message and its task, or a task and its first claim, commit together. `pulse_mandate_reservations` holds a mandate's budget in its executor computer's journal only; `pulse_tool_picks` holds one row per finished task for the local training export. Neither local table is replicated. The migration has a `down` (`rollback_journal`), which drops the three tables; a binary that reads schema 2 refuses a schema 3 journal until it is rolled back.
