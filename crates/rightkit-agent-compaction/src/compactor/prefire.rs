// Mechanism 2 (book §P2-3, 3-2): prefire with fingerprint validation.
//
// submodule -- shares its module scope, no
// mod/use headers of its own. `fingerprint_prefix` below was cross-checked
// against the reference at
// `repos/cli/grok-build/crates/codegen/xai-grok-shell/src/session/compaction.rs`
// (reachable via network share) after an initial length-based-hash defect
// was caught by adversarial review; it now matches the reference's
// tag+content hashing shape.

/// Cheap, non-cryptographic fingerprint over a message slice. Mirrors
/// grok-build's `fingerprint_prefix`
/// (`session/compaction.rs`): hash the count, then per message the role/tag
/// AND the actual text content -- never a length or any other proxy for
/// content, because two different strings can share a byte length and a
/// length-based hash would silently treat a same-length in-place edit as
/// "unchanged". Detects "the prefix this cache was built from is still the
/// prefix we have now" -- covering rewinds, edits (same-length or not), and
/// any other mutation between a prefire pass and the real trigger. Message
/// id is intentionally NOT hashed here (ids can be stable across a content
/// edit); `message_identity` below is for id-based lookups, not fingerprinting.
use super::*;

pub fn fingerprint_prefix(messages: &[TranscriptMessage]) -> String {
    fingerprint_of(messages.len(), messages.iter())
}

fn fingerprint_of<'a>(
    count: usize,
    messages: impl Iterator<Item = &'a TranscriptMessage>,
) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    count.hash(&mut hasher);
    for message in messages {
        let (tag, text) = message_tag_and_text(message);
        tag.hash(&mut hasher);
        text.hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// Role/tag discriminant plus the actual text content used for fingerprinting.
/// The tag distinguishes e.g. a User and a Tool message that happen to carry
/// identical text; the text itself (not its length) is what changes the
/// fingerprint on an in-place edit.
pub(super) fn message_tag_and_text(message: &TranscriptMessage) -> (u8, &str) {
    match message {
        TranscriptMessage::System { content, .. } => (0, content.as_str()),
        TranscriptMessage::User { content, .. } => (1, content.as_str()),
        TranscriptMessage::Assistant { content, .. } => (2, content.as_str()),
        TranscriptMessage::Tool { summary, .. } => (3, summary.as_str()),
        TranscriptMessage::Compact { summary, .. } => (4, summary.as_str()),
        TranscriptMessage::Fold { summary, .. } => (5, summary.as_str()),
    }
}

/// Shared by mechanism 5 (tag-based retention, see `compactor_cheap_prune.rs`)
/// for id-keyed always-keep lookups. NOT used by `fingerprint_prefix` --
/// fingerprinting hashes tag+content via `message_tag_and_text` above, never
/// a length. Defined once here since siblings share one module scope and
/// must not duplicate item names.
pub fn message_identity(message: &TranscriptMessage) -> (&str, usize) {
    match message {
        TranscriptMessage::System { id, content, .. } => (id.as_str(), content.len()),
        TranscriptMessage::User { id, content, .. } => (id.as_str(), content.len()),
        TranscriptMessage::Assistant { id, content, .. } => (id.as_str(), content.len()),
        TranscriptMessage::Tool { id, summary, .. } => (id.as_str(), summary.len()),
        TranscriptMessage::Compact { id, summary, .. } => (id.as_str(), summary.len()),
        TranscriptMessage::Fold { id, summary, .. } => (id.as_str(), summary.len()),
    }
}

/// Fingerprint over exactly the prefix a prefire pass at this keep_recent
/// would summarize -- the same partition prepare_authoritative computes.
pub fn prefire_fingerprint(transcript: &Transcript, keep_recent: usize) -> String {
    let messages = transcript.messages();
    let folded = folded_indexes(messages, recent_turn_message_count(messages, keep_recent));
    fingerprint_of(folded.len(), folded.iter().map(|index| &messages[*index]))
}

/// A background-prepared summary cached against the prefix it was built
/// from. Produced by Compactor::prefire_prepare, consumed by
/// Compactor::prefire_still_valid + Compactor::commit_prefired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefiredSummary {
    pub fingerprint: String,
    pub summary: String,
    pub dropped_count: usize,
}

/// `prefire_once`: a summary made ahead of the trigger and the messages it covers, by their
/// place in the transcript. Messages are only appended until a compaction or a rewind, so the
/// summary stays usable while those places hold the same text, whatever was added behind them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EarlySummary {
    covered: Vec<usize>,
    fingerprint: String,
    summary: String,
}

impl EarlySummary {
    /// Whether every covered message is still where it was, with the text it had.
    fn holds_for(&self, messages: &[TranscriptMessage]) -> bool {
        self.covered
            .last()
            .is_some_and(|last| *last < messages.len())
            && fingerprint_of(
                self.covered.len(),
                self.covered.iter().map(|index| &messages[*index]),
            ) == self.fingerprint
    }

    /// Of `messages`, which come from `transcript`, those this summary does not cover. A message
    /// whose id is also that of an uncovered one is returned: said twice, never dropped.
    fn not_covered(
        &self,
        transcript: &[TranscriptMessage],
        messages: &[TranscriptMessage],
    ) -> Vec<TranscriptMessage> {
        let covered: std::collections::HashSet<usize> = self.covered.iter().copied().collect();
        let mut covered_ids = std::collections::HashSet::new();
        let mut other_ids = std::collections::HashSet::new();
        for (index, message) in transcript.iter().enumerate() {
            if covered.contains(&index) {
                covered_ids.insert(message.id());
            } else {
                other_ids.insert(message.id());
            }
        }
        messages
            .iter()
            .filter(|message| {
                other_ids.contains(message.id()) || !covered_ids.contains(message.id())
            })
            .cloned()
            .collect()
    }
}

impl Compactor {
    /// `prefire_once`, background half: summarize what a compaction now would fold away and
    /// keep it until the next one.
    #[doc(hidden)]
    pub async fn prepare_early(
        &self,
        transcript: &Transcript,
        summarizer: Arc<dyn FallibleSummarizer>,
    ) -> Result<(), CompactError> {
        let prefired = self.prefire_prepare(transcript, summarizer.clone()).await;
        // The next call of the summarizer replaces its usage, so what this one cost is kept here.
        if let Some(usage) = summarizer.take_usage() {
            *self.early_usage.lock().unwrap() = Some(usage);
        }
        let Some(prefired) = prefired? else {
            return Ok(());
        };
        let messages = transcript.messages();
        let covered = folded_indexes(
            messages,
            recent_turn_message_count(messages, self.keep_recent),
        );
        *self.early.lock().unwrap() = Some(EarlySummary {
            covered,
            fingerprint: prefired.fingerprint,
            summary: prefired.summary,
        });
        Ok(())
    }

    /// Whether a kept early summary can still serve this transcript. A summary that cannot is
    /// dropped, so the caller may prepare another.
    #[doc(hidden)]
    pub fn has_early(&self, transcript: &Transcript) -> bool {
        let mut early = self.early.lock().unwrap();
        if early
            .as_ref()
            .is_some_and(|early| !early.holds_for(transcript.messages()))
        {
            *early = None;
        }
        early.is_some()
    }

    /// Whether any early summary is kept, usable or not.
    #[doc(hidden)]
    pub fn keeps_early(&self) -> bool {
        self.early.lock().unwrap().is_some()
    }

    /// What the early summary cost, once.
    #[doc(hidden)]
    pub fn take_early_usage(&self) -> Option<CompactionUsage> {
        self.early_usage.lock().unwrap().take()
    }

    #[doc(hidden)]
    pub fn forget_early(&self) {
        *self.early.lock().unwrap() = None;
    }

    /// At the trigger: the early summary, with the messages it does not cover folded in by one
    /// more call over those messages alone. `pruned` and `removed` are the whole fold-away set as
    /// the summarizer would read it and as it was. `None` when no early summary fits.
    pub(super) async fn summary_from_early(
        &self,
        transcript: &Transcript,
        pruned: &[TranscriptMessage],
        removed: &[TranscriptMessage],
        summarizer: &dyn FallibleSummarizer,
    ) -> Result<Option<String>, CompactError> {
        if !self.has_early(transcript) {
            return Ok(None);
        }
        // Kept until the compaction commits: a failed call below leaves it for the next attempt.
        let Some(early) = self.early.lock().unwrap().clone() else {
            return Ok(None);
        };
        let new_pruned = early.not_covered(transcript.messages(), pruned);
        let new_removed = early.not_covered(transcript.messages(), removed);
        if new_pruned.is_empty() && new_removed.is_empty() {
            return Ok(Some(early.summary));
        }
        let input = bounded_summarizer_input(
            &new_pruned,
            &new_removed,
            latest_request(transcript.messages()),
        );
        // Earlier summaries: with `compaction_carry_prior_summary` they are carried verbatim, here
        // the early one and later, by the caller, the ones before it. Otherwise the early summary
        // already holds them and is itself folded in by the summarizer.
        let summary = if crate::host_options::compaction_carry_prior_summary() {
            carry_prior_summary(
                &summarizer.try_summarize(&input, None).await?,
                Some(&early.summary),
            )
        } else {
            summarizer
                .try_summarize(&input, Some(&early.summary))
                .await?
        };
        Ok(Some(summary))
    }

    /// Mechanism 2 (prefire, background half). Run a summarization pass
    /// ahead of the real trigger -- callers invoke this off the hot path at
    /// threshold - prefire_lead_percent -- and cache both its fingerprint
    /// and result for later validation.
    pub async fn prefire_prepare(
        &self,
        transcript: &Transcript,
        summarizer: Arc<dyn FallibleSummarizer>,
    ) -> Result<Option<PrefiredSummary>, CompactError> {
        let fingerprint = prefire_fingerprint(transcript, self.keep_recent);
        let summarized = partition_recent_turns(transcript.messages().to_vec(), self.keep_recent).0;
        if summarized.is_empty() {
            return Ok(None);
        }
        // With the host option `compaction_carry_prior_summary` on, earlier summaries are carried
        // forward verbatim at commit time, so the summarizer sees only the new span.
        let prior_summary = if crate::host_options::compaction_carry_prior_summary() {
            None
        } else {
            extract_prior_summary(transcript)
        };
        let summarizer_input = bounded_summarizer_input(
            &summarized,
            &summarized,
            latest_request(transcript.messages()),
        );
        let summary = core_safety_pass(
            &summarizer
                .try_summarize(&summarizer_input, prior_summary.as_deref())
                .await?,
        );
        if summary.is_empty() {
            return Err(CompactError::Summarizer(
                "model returned an empty prefire summary".into(),
            ));
        }
        Ok(Some(PrefiredSummary {
            fingerprint,
            summary,
            dropped_count: summarized.len(),
        }))
    }

    /// Mechanism 2 (prefire, validation half). At the real trigger, check
    /// whether prefired was built from the prefix the transcript still
    /// has. true means the cache is reusable with NO blocking model call
    /// on the hot path; false means the prefix mutated (a rewind or edit)
    /// and the caller must refire via compact_authoritative.
    pub fn prefire_still_valid(&self, transcript: &Transcript, prefired: &PrefiredSummary) -> bool {
        prefire_fingerprint(transcript, self.keep_recent) == prefired.fingerprint
    }

    /// Commit an already-validated prefired summary. NO summarizer call is
    /// made here -- this is the whole point of mechanism 2. Callers MUST
    /// have checked prefire_still_valid first; committing an unchecked
    /// stale prefire would apply a summary to the wrong prefix.
    pub fn commit_prefired(
        &self,
        transcript: &mut Transcript,
        prefired: PrefiredSummary,
        session_id: &str,
        workspace_root: &std::path::Path,
    ) -> CompactionResult {
        let kept = partition_recent_turns(transcript.messages().to_vec(), self.keep_recent).1;
        let summary = if crate::host_options::compaction_carry_prior_summary() {
            core_safety_pass(&carry_prior_summary(
                &prefired.summary,
                extract_prior_summary(transcript).as_deref(),
            ))
        } else {
            prefired.summary
        };
        let compact_message = TranscriptMessage::Compact {
            id: format!("compact-{}", now_iso()),
            created_at: now_iso(),
            summary: summary.clone(),
            dropped_count: prefired.dropped_count as i32,
            pinned: true,
        };
        let provider = self.memory_block_provider.as_deref();
        let replacement = rebuild_authoritative_messages(
            kept,
            compact_message,
            session_id,
            workspace_root,
            provider,
        );
        transcript.replace(replacement);
        CompactionResult {
            summary,
            dropped_count: prefired.dropped_count,
        }
    }
}

#[cfg(test)]
mod early_summary_tests {
    use super::*;

    /// Records what it was given and answers with the ids it saw.
    #[derive(Default)]
    struct Recorder {
        calls: std::sync::Mutex<Vec<(Vec<String>, Option<String>)>>,
        fail: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl FallibleSummarizer for Recorder {
        async fn try_summarize(
            &self,
            messages: &[TranscriptMessage],
            prior_summary: Option<&str>,
        ) -> Result<String, CompactError> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(CompactError::Summarizer("no answer".into()));
            }
            let texts: Vec<String> = messages
                .iter()
                .map(|message| message_tag_and_text(message).1.to_string())
                .collect();
            let summary = format!("{} {}", prior_summary.unwrap_or("start"), texts.join(" "));
            self.calls
                .lock()
                .unwrap()
                .push((texts, prior_summary.map(str::to_string)));
            Ok(summary)
        }
    }

    fn turn(transcript: &mut Transcript, n: usize) {
        transcript.push_user(format!("ask-{n}"));
        transcript.push_assistant(format!("answer-{n}"), None, Vec::new());
    }

    fn history(turns: usize) -> Transcript {
        let mut transcript = Transcript::new();
        transcript.push_system("system");
        for n in 0..turns {
            turn(&mut transcript, n);
        }
        transcript
    }

    fn folded(transcript: &Transcript, compactor: &Compactor) -> Vec<TranscriptMessage> {
        partition_recent_turns(transcript.messages().to_vec(), compactor.keep_recent).0
    }

    #[test]
    fn the_indexes_name_the_messages_the_partition_folds() {
        let transcript = history(6);
        let messages = transcript.messages();
        let by_index: Vec<&str> = folded_indexes(messages, recent_turn_message_count(messages, 2))
            .into_iter()
            .map(|index| messages[index].id())
            .collect();
        let folded = partition_recent_turns(messages.to_vec(), 2).0;
        let by_partition: Vec<&str> = folded.iter().map(TranscriptMessage::id).collect();
        assert!(!by_index.is_empty());
        assert_eq!(by_index, by_partition);
    }

    #[tokio::test]
    async fn messages_added_after_the_early_summary_are_folded_in_and_none_is_lost() {
        let compactor = Compactor::new(0, 2);
        let recorder = Arc::new(Recorder::default());
        let mut transcript = history(5);
        compactor
            .prepare_early(&transcript, recorder.clone())
            .await
            .unwrap();
        for n in 5..9 {
            turn(&mut transcript, n);
            assert!(compactor.has_early(&transcript));
        }
        let folded = folded(&transcript, &compactor);
        let summary = compactor
            .summary_from_early(&transcript, &folded, &folded, recorder.as_ref())
            .await
            .unwrap()
            .expect("the early summary fits");
        for message in &folded {
            assert!(summary.contains(message_tag_and_text(message).1));
        }
        let calls = recorder.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(!calls[1].0.iter().any(|text| calls[0].0.contains(text)));
    }

    #[tokio::test]
    async fn an_unchanged_transcript_needs_no_second_call() {
        let compactor = Compactor::new(0, 2);
        let recorder = Arc::new(Recorder::default());
        let transcript = history(5);
        compactor
            .prepare_early(&transcript, recorder.clone())
            .await
            .unwrap();
        let folded = folded(&transcript, &compactor);
        let summary = compactor
            .summary_from_early(&transcript, &folded, &folded, recorder.as_ref())
            .await
            .unwrap();
        assert!(summary.is_some());
        assert_eq!(recorder.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_rewound_or_edited_history_does_not_use_it() {
        let compactor = Compactor::new(0, 2);
        let recorder = Arc::new(Recorder::default());
        let mut transcript = history(5);
        compactor
            .prepare_early(&transcript, recorder.clone())
            .await
            .unwrap();
        transcript.trim_before_user_matching(|text| text == "ask-1", 0);
        for n in 10..20 {
            turn(&mut transcript, n);
        }
        assert!(!compactor.has_early(&transcript));
        let folded = folded(&transcript, &compactor);
        let summary = compactor
            .summary_from_early(&transcript, &folded, &folded, recorder.as_ref())
            .await
            .unwrap();
        assert!(summary.is_none());
    }

    #[tokio::test]
    async fn a_failed_update_keeps_the_early_summary_for_the_next_attempt() {
        let compactor = Compactor::new(0, 2);
        let recorder = Arc::new(Recorder::default());
        let mut transcript = history(5);
        compactor
            .prepare_early(&transcript, recorder.clone())
            .await
            .unwrap();
        turn(&mut transcript, 5);
        recorder
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let folded = folded(&transcript, &compactor);
        assert!(compactor
            .summary_from_early(&transcript, &folded, &folded, recorder.as_ref())
            .await
            .is_err());
        assert!(compactor.has_early(&transcript));
    }

    #[tokio::test]
    async fn a_compaction_for_its_price_keeps_eight_messages_live_and_on_replay() {
        let compactor = Compactor::new(0, 8);
        let root = std::path::Path::new("/w");
        let mut live = Transcript::new();
        live.push_user("the task");
        for n in 0..30 {
            live.push_assistant(format!("step-{n}"), None, Vec::new());
        }
        let mut replayed = live.clone();
        let prepared = compactor
            .prepare_authoritative_for_price(&live, Arc::new(Recorder::default()), "s", root, 0)
            .await
            .unwrap()
            .expect("there is history to fold");
        let (summary, turns) = (prepared.summary.clone(), prepared.retained_turns);
        compactor.commit_authoritative(&mut live, prepared);
        let texts = |transcript: &Transcript| -> Vec<String> {
            transcript
                .messages()
                .iter()
                .filter(|message| !matches!(message, TranscriptMessage::System { .. }))
                .map(|message| message_tag_and_text(message).1.to_string())
                .collect()
        };
        let kept = texts(&live);
        assert!(kept.contains(&"the task".to_string()));
        assert!(!kept.contains(&"step-21".to_string()));
        assert!(kept.contains(&"step-22".to_string()));
        Compactor::new(0, turns).replay_authoritative_boundary(
            &mut replayed,
            "c".into(),
            "t".into(),
            summary,
            22,
            "s",
            root,
        );
        assert_eq!(texts(&replayed), kept);
    }

    #[test]
    fn a_message_that_shares_its_id_with_a_covered_one_is_not_dropped() {
        let message = |text: &str| TranscriptMessage::user("same-id", "t", text, None, false);
        let transcript = [message("old"), message("new")];
        let early = EarlySummary {
            covered: vec![0],
            fingerprint: fingerprint_prefix(&transcript[..1]),
            summary: "old".into(),
        };
        assert!(early.holds_for(&transcript));
        assert_eq!(early.not_covered(&transcript, &transcript[1..]).len(), 1);
    }
}
