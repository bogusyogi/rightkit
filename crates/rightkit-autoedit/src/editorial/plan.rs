//! The editorial plan: analysis, per-item review and resolution into one
//! undoable timeline action group.

use std::collections::BTreeMap;

use crate::cuts::{
    apply_group, plan_cuts, self_talk, soft_filler_gate, undo_group, ActionGroup, AppliedGroup,
    CutPlan, Decision, KeptRange, ManualRemoval, RealiseOptions, Removal, RemovalReason,
    RuleConfig, TimeMap, Verdict,
};
use rightkit_timeline::{Fps, Ticks, TimelineStore};
use rightkit_transcript::Transcript;
use serde::{Deserialize, Serialize};

use crate::editorial::beats::{self, Beat};
use crate::editorial::config::EditorialConfig;
use crate::editorial::error::EditorialError;
use crate::editorial::item::{
    word_draft, Category, Draft, EditorialItem, Evidence, ItemAction, ItemKind, Tier,
};
use crate::editorial::retake::TakeGroup;
use crate::editorial::util::{first_word_at, join, words_of, Wd};
use crate::editorial::{deadair, disfluency, retake};

pub const SCHEMA: &str = "cutright.editorial.v1";
const TICKS_PER_MS: i64 = 705_600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditorialPlan {
    pub schema: String,
    /// `ed-<8 hex>` over the items and configuration.
    pub id: String,
    pub source_blake3: String,
    pub fps: Fps,
    pub source_duration_ms: u64,
    pub config: EditorialConfig,
    /// Proposed edits in source-time order.
    pub items: Vec<EditorialItem>,
    /// Narrative structure of the transcript (annotation; never reorders).
    pub beats: Vec<Beat>,
    /// Retake groups: every take ranked and explained; the chosen one is kept.
    pub take_groups: Vec<TakeGroup>,
    /// Retake cases the deterministic rules kept and marked for a later judge
    /// (self-talk and soft-filler escalations). Nothing here is cut.
    #[serde(default)]
    pub retake_escalations: Vec<RetakeEscalation>,
}

/// A retake case kept by a deterministic rule and marked for escalation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetakeEscalation {
    /// `self_talk` or `soft_filler`.
    pub rule: String,
    /// First word index (transcript word order).
    pub first: usize,
    /// Exclusive end word index.
    pub end: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub reason: String,
}

fn escalation(
    words: &[Wd],
    rule: &str,
    first: usize,
    end: usize,
    reason: String,
) -> RetakeEscalation {
    RetakeEscalation {
        rule: rule.to_string(),
        first,
        end,
        start_ms: words[first].start,
        end_ms: words[end - 1].end,
        text: join(words, first, end),
        reason,
    }
}

/// Accept / reject verdicts by item id. Items without a verdict follow their
/// tier: `Auto` accepted, `Suggest` rejected.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Review {
    verdicts: BTreeMap<String, bool>,
}

impl Review {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn accept(&mut self, id: &str) -> &mut Self {
        self.verdicts.insert(id.to_string(), true);
        self
    }

    pub fn reject(&mut self, id: &str) -> &mut Self {
        self.verdicts.insert(id.to_string(), false);
        self
    }

    pub fn accept_all(plan: &EditorialPlan) -> Self {
        Self {
            verdicts: plan.items.iter().map(|i| (i.id.clone(), true)).collect(),
        }
    }

    pub fn reject_all(plan: &EditorialPlan) -> Self {
        Self {
            verdicts: plan.items.iter().map(|i| (i.id.clone(), false)).collect(),
        }
    }

    /// Accepts or rejects every item of one category.
    pub fn set_category(
        &mut self,
        plan: &EditorialPlan,
        category: Category,
        accept: bool,
    ) -> &mut Self {
        for i in plan.items.iter().filter(|i| i.category() == category) {
            self.verdicts.insert(i.id.clone(), accept);
        }
        self
    }

    /// Keeps take `index` of `group_id` and removes its siblings (overrides
    /// the verdicts of the group's retake items; everything else is untouched).
    pub fn pick_take(
        &mut self,
        plan: &EditorialPlan,
        group_id: &str,
        index: usize,
    ) -> Result<&mut Self, EditorialError> {
        let group = plan
            .take_groups
            .iter()
            .find(|g| g.id == group_id)
            .filter(|g| index < g.takes.len())
            .ok_or_else(|| EditorialError::UnknownItem(format!("{group_id}#{index}")))?;
        for t in &group.takes {
            if !t.item_id.is_empty() {
                self.verdicts.insert(t.item_id.clone(), t.index != index);
            }
        }
        Ok(self)
    }

    pub fn is_accepted(&self, item: &EditorialItem) -> bool {
        self.verdicts
            .get(&item.id)
            .copied()
            .unwrap_or_else(|| item.default_accepted())
    }

    fn validate(&self, plan: &EditorialPlan) -> Result<(), EditorialError> {
        match self
            .verdicts
            .keys()
            .find(|id| !plan.items.iter().any(|i| &i.id == *id))
        {
            Some(id) => Err(EditorialError::UnknownItem(id.clone())),
            None => Ok(()),
        }
    }
}

/// What one item did in a resolved edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemOutcome {
    pub item_id: String,
    pub accepted: bool,
    /// Source milliseconds of this item's extent that the edit removes.
    pub removed_ms: i64,
    /// Indices into `ActionGroup::actions` of the clip actions at the cut(s)
    /// this item produced (empty when rejected or nothing was removed).
    pub action_indices: Vec<usize>,
}

/// An editorial plan resolved under a review.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedEdit {
    pub cut_plan: CutPlan,
    /// The whole edit as one ordered, undoable action group.
    pub group: ActionGroup,
    pub time_map: TimeMap,
    pub outcomes: Vec<ItemOutcome>,
}

impl ResolvedEdit {
    /// Applies the group to `store`; all-or-nothing.
    pub fn apply(&self, store: &mut TimelineStore) -> Result<AppliedGroup, EditorialError> {
        Ok(apply_group(store, &self.group)?)
    }

    /// Undoes an applied group; it must still be the latest edit.
    pub fn undo(store: &mut TimelineStore, applied: &AppliedGroup) -> Result<(), EditorialError> {
        Ok(undo_group(store, applied)?)
    }
}

impl EditorialPlan {
    pub fn item(&self, id: &str) -> Option<&EditorialItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("plan serializes")
    }

    /// Resolves the plan under `review` into a cut plan and one action group.
    pub fn resolve(
        &self,
        transcript: &Transcript,
        envelope: Option<&[f32]>,
        review: &Review,
        opts: &RealiseOptions,
    ) -> Result<ResolvedEdit, EditorialError> {
        if transcript.source_blake3 != self.source_blake3 {
            return Err(EditorialError::SourceMismatch {
                expected: self.source_blake3.clone(),
                found: transcript.source_blake3.clone(),
            });
        }
        review.validate(self)?;
        let accepted: Vec<bool> = self.items.iter().map(|i| review.is_accepted(i)).collect();
        let mut cfg = self.config.cuts.clone();
        cfg.remove_fillers = false;
        cfg.retake.enabled = false;
        let mut word_items: Vec<usize> = Vec::new();
        for (n, it) in self.items.iter().enumerate() {
            if let (true, ItemAction::RemoveWords { first, end }) = (accepted[n], &it.action) {
                cfg.manual_removals.push(ManualRemoval {
                    start_ms: transcript.words[*first].start_ms,
                    end_ms: transcript.words[end - 1].end_ms,
                });
                word_items.push(n);
            }
        }
        let silence: Vec<usize> = (0..self.items.len())
            .filter(|&n| matches!(self.items[n].action, ItemAction::ShortenPause { .. }))
            .collect();
        let silence_accepted = silence.iter().filter(|&&n| accepted[n]).count();
        if !silence.is_empty() && silence_accepted == 0 {
            cfg.remove_silence = false;
        }
        let mut plan = match plan_cuts(transcript, envelope, &cfg, self.fps) {
            Ok(plan) => plan,
            // A multi-file edit can replace all speech from a losing source.
            // Keep the single-source cut engine's NothingKept guard; accept an
            // empty contribution only with explicit accepted cross-file evidence
            // & word coverage from accepted editorial removals.
            Err(crate::cuts::CutError::NothingKept)
                if word_items.iter().any(|&n| {
                    self.items[n].kind == ItemKind::CrossFileRetake
                        && self.items[n]
                            .evidence
                            .kept_source
                            .as_deref()
                            .is_some_and(|s| s != self.source_blake3)
                }) && (0..transcript.words.len()).all(|i| {
                    word_items.iter().any(|&n| {
                        matches!(self.items[n].action, ItemAction::RemoveWords { first, end }
                            if i >= first && i < end)
                    })
                }) =>
            {
                CutPlan {
                    preset: cfg.preset,
                    source: rightkit_timeline::SourceId::new(self.source_blake3.clone())
                        .map_err(|_| crate::cuts::CutError::SourceId(self.source_blake3.clone()))?,
                    fps: self.fps,
                    source_duration_ms: transcript.duration_ms,
                    kept: Vec::new(),
                    kept_words: Vec::new(),
                    removed: Vec::new(),
                    decisions: word_items
                        .iter()
                        .map(|&n| {
                            let item = &self.items[n];
                            Decision {
                                kind: RemovalReason::Manual,
                                start_ms: item.start_ms,
                                end_ms: item.end_ms,
                                text: item.evidence.text.clone(),
                                kept_text: item.evidence.kept_text.clone(),
                                detail: item.reason.clone(),
                            }
                        })
                        .collect(),
                }
            }
            Err(error) => return Err(error.into()),
        };

        // Name the manual removals after what the items are.
        let mut used = vec![false; plan.decisions.len()];
        for &n in &word_items {
            let it = &self.items[n];
            let ItemAction::RemoveWords { first, end } = it.action else {
                continue;
            };
            let (s, e) = (
                transcript.words[first].start_ms as i64,
                transcript.words[end - 1].end_ms as i64,
            );
            if let Some(d) = (0..plan.decisions.len()).find(|&d| {
                !used[d]
                    && plan.decisions[d].kind == RemovalReason::Manual
                    && plan.decisions[d].start_ms == s
                    && plan.decisions[d].end_ms <= e
            }) {
                used[d] = true;
                plan.decisions[d].kind = match it.kind {
                    ItemKind::Filler => RemovalReason::Filler,
                    ItemKind::Retake | ItemKind::MarkedRetake | ItemKind::CrossFileRetake => {
                        RemovalReason::Retake
                    }
                    _ => RemovalReason::Manual,
                };
                plan.decisions[d].detail = format!("{}: {}", kind_name(it.kind), it.reason);
                if let Some(k) = &it.evidence.kept_text {
                    plan.decisions[d].kept_text = Some(k.clone());
                }
            }
        }

        let fps = self.fps;
        let duration = Ticks(transcript.duration_ms as i64 * TICKS_PER_MS);
        let mut kept: Vec<(Ticks, Ticks)> = plan
            .kept
            .iter()
            .map(|k| (k.source_in, k.source_out))
            .collect();
        if silence_accepted > 0 {
            for &n in &silence {
                if let (false, ItemAction::ShortenPause { start_ms, end_ms }) =
                    (accepted[n], &self.items[n].action)
                {
                    let (s, e) = inward(fps, *start_ms, *end_ms, duration);
                    if e > s {
                        kept.push((s, e));
                    }
                }
            }
            kept.sort();
            kept = merge(kept);
        }
        // Frame alignment may extend a kept neighbour into an accepted losing
        // take when no frame boundary fits between the words. Clamp cross-file
        // removals to their exact transcript extent after pause restoration:
        // both video & linked audio trims must exclude every losing word.
        for &n in &word_items {
            if self.items[n].kind == ItemKind::CrossFileRetake {
                let ItemAction::RemoveWords { first, end } = self.items[n].action else {
                    continue;
                };
                let s = Ticks::from_millis(transcript.words[first].start_ms as i64);
                let e = Ticks::from_millis(transcript.words[end - 1].end_ms as i64);
                kept = subtract(kept, s, e);
            }
        }
        for (n, it) in self.items.iter().enumerate() {
            if let (true, ItemAction::RemoveRange { start_ms, end_ms }) = (accepted[n], &it.action)
            {
                let (s, e) = inward(fps, *start_ms, *end_ms, duration);
                if e > s {
                    kept = subtract(kept, s, e);
                    plan.decisions.push(Decision {
                        kind: RemovalReason::Silence,
                        start_ms: *start_ms,
                        end_ms: *end_ms,
                        text: String::new(),
                        kept_text: None,
                        detail: format!("{}: {}", kind_name(it.kind), it.reason),
                    });
                }
            }
        }
        plan.kept = kept
            .into_iter()
            .filter(|(a, b)| b > a)
            .map(|(a, b)| KeptRange {
                source_in: a,
                source_out: b,
            })
            .collect();
        plan.decisions.sort_by(|a, b| {
            (a.start_ms, a.end_ms, a.kind, &a.text).cmp(&(b.start_ms, b.end_ms, b.kind, &b.text))
        });
        plan.removed = removals(&plan.kept, duration, &plan.decisions);

        let group = plan.group(opts);
        let time_map = plan.time_map();
        let stride = 1 + usize::from(opts.with_audio);
        let gaps = gaps_ms(&plan.kept, duration);
        let outcomes = self
            .items
            .iter()
            .enumerate()
            .map(|(n, it)| {
                let mut removed_ms = 0;
                let mut idx: Vec<usize> = Vec::new();
                for (g, &(a, b)) in gaps.iter().enumerate() {
                    let ov = (it.end_ms.min(b) - it.start_ms.max(a)).max(0);
                    if ov > 0 {
                        removed_ms += ov;
                        if accepted[n] {
                            // gap g sits between kept[g-1] and kept[g]
                            for k in [g.wrapping_sub(1), g] {
                                if k < plan.kept.len() {
                                    idx.extend((0..stride).map(|s| k * stride + s));
                                }
                            }
                        }
                    }
                }
                idx.sort();
                idx.dedup();
                ItemOutcome {
                    item_id: it.id.clone(),
                    accepted: accepted[n],
                    removed_ms,
                    action_indices: idx,
                }
            })
            .collect();
        Ok(ResolvedEdit {
            cut_plan: plan,
            group,
            time_map,
            outcomes,
        })
    }
}

impl EditorialPlan {
    /// Appends extra items (e.g. cross-file retakes discovered after the
    /// per-source pass), re-derives item ids and rehashes the plan id.
    pub fn extend(&mut self, mut extra: Vec<EditorialItem>) {
        self.items.append(&mut extra);
        self.items.sort_by(|a, b| {
            (a.start_ms, a.end_ms, a.kind, &a.reason)
                .cmp(&(b.start_ms, b.end_ms, b.kind, &b.reason))
        });
        assign_ids(&mut self.items);
        self.id = String::new();
        let hash = blake3::hash(&self.to_json());
        self.id = format!("ed-{}", &hash.to_hex()[..8]);
    }

    /// Resolves a transcript-free plan (visual/silent footage): the timeline
    /// starts as the whole source and accepted [`ItemAction::RemoveRange`]
    /// items subtract from it, frame-aligned inward. Word-level actions are
    /// meaningless here and are ignored.
    pub fn resolve_visual(
        &self,
        review: &Review,
        opts: &RealiseOptions,
    ) -> Result<ResolvedEdit, EditorialError> {
        review.validate(self)?;
        let fps = self.fps;
        let duration = Ticks(self.source_duration_ms as i64 * TICKS_PER_MS);
        if duration.0 <= 0 {
            return Err(crate::cuts::CutError::NothingKept.into());
        }
        let accepted: Vec<bool> = self.items.iter().map(|i| review.is_accepted(i)).collect();
        let mut kept: Vec<(Ticks, Ticks)> = vec![(Ticks::ZERO, duration)];
        let mut decisions: Vec<Decision> = Vec::new();
        for (n, it) in self.items.iter().enumerate() {
            let ItemAction::RemoveRange { start_ms, end_ms } = it.action else {
                continue;
            };
            if !accepted[n] {
                continue;
            }
            let (s, e) = inward(fps, start_ms, end_ms, duration);
            if e <= s {
                continue;
            }
            kept = subtract(kept, s, e);
            decisions.push(Decision {
                kind: match it.kind {
                    ItemKind::Retake | ItemKind::MarkedRetake | ItemKind::CrossFileRetake => {
                        RemovalReason::Retake
                    }
                    ItemKind::DeadSpace | ItemKind::WeakSegment => RemovalReason::Visual,
                    _ => RemovalReason::Manual,
                },
                start_ms,
                end_ms,
                text: String::new(),
                kept_text: it.evidence.kept_text.clone(),
                detail: format!("{}: {}", kind_name(it.kind), it.reason),
            });
        }
        let source = rightkit_timeline::SourceId::new(self.source_blake3.clone())
            .map_err(|_| crate::cuts::CutError::SourceId(self.source_blake3.clone()))?;
        let mut plan = CutPlan {
            preset: self.config.cuts.preset,
            source,
            fps,
            source_duration_ms: self.source_duration_ms,
            kept: kept
                .into_iter()
                .filter(|(a, b)| b > a)
                .map(|(a, b)| KeptRange {
                    source_in: a,
                    source_out: b,
                })
                .collect(),
            kept_words: Vec::new(),
            removed: Vec::new(),
            decisions,
        };
        if plan.kept.is_empty() {
            return Err(crate::cuts::CutError::NothingKept.into());
        }
        plan.decisions.sort_by(|a, b| {
            (a.start_ms, a.end_ms, a.kind, &a.text).cmp(&(b.start_ms, b.end_ms, b.kind, &b.text))
        });
        plan.removed = removals(&plan.kept, duration, &plan.decisions);
        let group = plan.group(opts);
        let time_map = plan.time_map();
        let stride = 1 + usize::from(opts.with_audio);
        let gaps = gaps_ms(&plan.kept, duration);
        let outcomes = self
            .items
            .iter()
            .enumerate()
            .map(|(n, it)| {
                let mut removed_ms = 0;
                let mut idx: Vec<usize> = Vec::new();
                for (g, &(a, b)) in gaps.iter().enumerate() {
                    let ov = (it.end_ms.min(b) - it.start_ms.max(a)).max(0);
                    if ov > 0 {
                        removed_ms += ov;
                        if accepted[n] {
                            for k in [g.wrapping_sub(1), g] {
                                if k < plan.kept.len() {
                                    idx.extend((0..stride).map(|s| k * stride + s));
                                }
                            }
                        }
                    }
                }
                idx.sort();
                idx.dedup();
                ItemOutcome {
                    item_id: it.id.clone(),
                    accepted: accepted[n],
                    removed_ms,
                    action_indices: idx,
                }
            })
            .collect();
        Ok(ResolvedEdit {
            cut_plan: plan,
            group,
            time_map,
            outcomes,
        })
    }
}

/// Analyses `transcript` (and the optional per-10 ms RMS `envelope`) into a
/// reviewable plan. Pure and deterministic.
pub fn analyze(
    transcript: &Transcript,
    envelope: Option<&[f32]>,
    cfg: &EditorialConfig,
    fps: Fps,
) -> Result<EditorialPlan, EditorialError> {
    transcript.validate().map_err(crate::cuts::CutError::from)?;
    let words = words_of(transcript);
    // The cut engine's own decisions are the baseline the editorial items build on.
    let baseline = plan_cuts(transcript, envelope, &cfg.cuts, fps)?;
    let punctuated = retake::is_punctuated(&words);
    let mut drafts: Vec<Draft> = Vec::new();

    // Soft-filler gate and self-talk: escalated cases are listed, never cut. A Keep or
    // Escalate gate verdict vetoes the baseline filler it covers.
    let rule_cfg = RuleConfig::default();
    let gate = soft_filler_gate(&transcript.words, &rule_cfg);
    let mut retake_escalations: Vec<RetakeEscalation> = Vec::new();
    for h in self_talk(&transcript.words, &rule_cfg) {
        if h.verdict == Verdict::Escalate {
            retake_escalations.push(escalation(&words, "self_talk", h.first, h.end, h.reason));
        }
    }
    for h in gate.iter().filter(|h| h.verdict == Verdict::Escalate) {
        retake_escalations.push(escalation(
            &words,
            "soft_filler",
            h.first,
            h.end,
            h.reason.clone(),
        ));
    }

    for d in &baseline.decisions {
        match d.kind {
            RemovalReason::Silence => {
                let position = if d.detail.starts_with("leading") {
                    "before the first word"
                } else if d.detail.starts_with("trailing") {
                    "after the last word"
                } else if d.detail.starts_with("pause ") {
                    "between words"
                } else {
                    continue; // inherent to a word-removal cut, not a separate edit
                };
                drafts.push(Draft {
                    kind: ItemKind::Silence,
                    tier: Tier::Auto,
                    confidence: 0.95,
                    start_ms: d.start_ms,
                    end_ms: d.end_ms,
                    reason: d.detail.clone(),
                    evidence: Evidence {
                        notes: vec![position.to_string()],
                        signals: {
                            let mut sig = std::collections::BTreeMap::new();
                            sig.insert("removed_ms".to_string(), (d.end_ms - d.start_ms) as f64);
                            // Full pause length (kept + removed), parsed from "pause N ms ...".
                            if let Some(n) = d
                                .detail
                                .strip_prefix("pause ")
                                .and_then(|r| r.split_whitespace().next())
                                .and_then(|n| n.parse::<i64>().ok())
                            {
                                sig.insert("pause_ms".to_string(), n as f64);
                            }
                            sig
                        },
                        ..Evidence::default()
                    },
                    action: ItemAction::ShortenPause {
                        start_ms: d.start_ms,
                        end_ms: d.end_ms,
                    },
                    take: None,
                });
            }
            RemovalReason::Filler => {
                let first = first_word_at(&words, d.start_ms);
                let end = first_word_at(&words, d.end_ms);
                if first < end {
                    if gate
                        .iter()
                        .any(|h| h.verdict != Verdict::Cut && h.first < end && first < h.end)
                    {
                        continue; // the soft-filler gate keeps or escalates this filler
                    }
                    let context = d.detail.starts_with("isolated");
                    drafts.push(word_draft(
                        &words,
                        ItemKind::Filler,
                        first,
                        end,
                        Tier::Auto,
                        if context { 0.7 } else { 0.9 },
                        d.detail.clone(),
                    ));
                }
            }
            RemovalReason::Retake | RemovalReason::Manual | RemovalReason::Visual => {}
        }
    }

    let mut rt = retake::detect(&words, &baseline.decisions, envelope, cfg, punctuated);
    let mut take_groups = std::mem::take(&mut rt.groups);
    drafts.extend(rt.drafts);
    drafts.extend(retake::marked(&words, &cfg.retake, &rt.protected));
    drafts.extend(disfluency::detect(&words, &cfg.disfluency));
    drafts.extend(deadair::detect(transcript, &words, envelope, cfg));

    let mut items: Vec<EditorialItem> = drafts.into_iter().map(Draft::into_item).collect();
    items.sort_by(|a, b| {
        (a.start_ms, a.end_ms, a.kind, &a.reason).cmp(&(b.start_ms, b.end_ms, b.kind, &b.reason))
    });
    // Word-removal items must not be empty or out of range.
    items.retain(|i| match i.action {
        ItemAction::RemoveWords { first, end } => first < end && end <= words.len(),
        _ => i.end_ms > i.start_ms,
    });
    assign_ids(&mut items);
    cover(&mut items);
    let beats = beats::segment(&words, transcript.duration_ms as i64, &cfg.beats);
    for it in &mut items {
        it.beat_id = beats
            .iter()
            .rev()
            .find(|b| b.start_ms <= it.start_ms)
            .or(beats.first())
            .map(|b| b.id.clone());
    }
    retake_escalations.sort_by_key(|e| (e.first, e.end));
    let mut plan = EditorialPlan {
        schema: SCHEMA.to_string(),
        id: String::new(),
        source_blake3: transcript.source_blake3.clone(),
        fps,
        source_duration_ms: transcript.duration_ms,
        config: cfg.clone(),
        items,
        beats,
        take_groups: Vec::new(),
        retake_escalations,
    };
    for g in &mut take_groups {
        for t in &mut g.takes {
            if let Some(it) = plan.items.iter().find(|i| {
                i.take
                    .as_ref()
                    .is_some_and(|r| r.group_id == g.id && r.index == t.index)
            }) {
                t.item_id = it.id.clone();
            }
        }
    }
    plan.take_groups = take_groups;
    let hash = blake3::hash(&plan.to_json());
    plan.id = format!("ed-{}", &hash.to_hex()[..8]);
    Ok(plan)
}

pub(crate) fn kind_name(k: ItemKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub(crate) fn assign_ids(items: &mut [EditorialItem]) {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for it in items.iter_mut() {
        let key = format!(
            "{}:{}:{}:{:?}",
            kind_name(it.kind),
            it.start_ms,
            it.end_ms,
            it.action
        );
        let hash = blake3::hash(key.as_bytes());
        let base = format!("ed-{}-{}", kind_name(it.kind), &hash.to_hex()[..8]);
        let n = seen.entry(base.clone()).or_insert(0);
        *n += 1;
        it.id = if *n == 1 { base } else { format!("{base}-{n}") };
    }
}

/// Marks items whose words another item already removes.
fn cover(items: &mut [EditorialItem]) {
    let spans: Vec<Option<(usize, usize)>> = items.iter().map(EditorialItem::word_span).collect();
    for a in 0..items.len() {
        let Some((af, ae)) = spans[a] else { continue };
        let mut best: Option<usize> = None;
        for b in 0..items.len() {
            let Some((bf, be)) = spans[b] else { continue };
            if a == b || !(bf <= af && ae <= be) {
                continue;
            }
            let bigger = (be - bf) > (ae - af);
            if !bigger && items[b].kind.priority() >= items[a].kind.priority() {
                continue;
            }
            let better = best.is_none_or(|c| {
                (items[b].kind.priority(), be - bf)
                    < (items[c].kind.priority(), spans[c].map_or(0, |s| s.1 - s.0))
            });
            if better {
                best = Some(b);
            }
        }
        if let Some(b) = best {
            items[a].covered_by = Some(items[b].id.clone());
        }
    }
}

fn ceil_frame(fps: Fps, t: Ticks) -> Ticks {
    let mut f = fps.ticks_to_frame(t).max(0);
    while fps.frame_to_ticks(f) < t {
        f += 1;
    }
    while f > 0 && fps.frame_to_ticks(f - 1) >= t {
        f -= 1;
    }
    fps.frame_to_ticks(f)
}

fn floor_frame(fps: Fps, t: Ticks) -> Ticks {
    let mut f = fps.ticks_to_frame(t).max(0);
    while f > 0 && fps.frame_to_ticks(f) > t {
        f -= 1;
    }
    while fps.frame_to_ticks(f + 1) <= t {
        f += 1;
    }
    fps.frame_to_ticks(f)
}

/// The largest frame-aligned range inside `[start_ms, end_ms]`.
fn inward(fps: Fps, start_ms: i64, end_ms: i64, duration: Ticks) -> (Ticks, Ticks) {
    let s = ceil_frame(fps, Ticks(start_ms.max(0) * TICKS_PER_MS));
    let e_raw = Ticks((end_ms * TICKS_PER_MS).min(duration.0));
    let e = if e_raw >= duration {
        e_raw
    } else {
        floor_frame(fps, e_raw)
    };
    (s, e)
}

fn merge(sorted: Vec<(Ticks, Ticks)>) -> Vec<(Ticks, Ticks)> {
    let mut out: Vec<(Ticks, Ticks)> = Vec::new();
    for (a, b) in sorted {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn subtract(kept: Vec<(Ticks, Ticks)>, s: Ticks, e: Ticks) -> Vec<(Ticks, Ticks)> {
    let mut out = Vec::new();
    for (a, b) in kept {
        if b <= s || a >= e {
            out.push((a, b));
            continue;
        }
        if a < s {
            out.push((a, s));
        }
        if b > e {
            out.push((e, b));
        }
    }
    out
}

fn gaps_ms(kept: &[KeptRange], duration: Ticks) -> Vec<(i64, i64)> {
    let ms = |t: Ticks| t.to_units(1000);
    let mut gaps = Vec::new();
    let mut cursor = Ticks::ZERO;
    for k in kept {
        gaps.push((ms(cursor), ms(k.source_in)));
        cursor = k.source_out;
    }
    gaps.push((ms(cursor), ms(duration)));
    gaps
}

fn removals(kept: &[KeptRange], duration: Ticks, decisions: &[Decision]) -> Vec<Removal> {
    let mut gaps: Vec<(Ticks, Ticks)> = Vec::new();
    let mut cursor = Ticks::ZERO;
    for k in kept {
        if k.source_in > cursor {
            gaps.push((cursor, k.source_in));
        }
        cursor = k.source_out;
    }
    if duration > cursor {
        gaps.push((cursor, duration));
    }
    gaps.into_iter()
        .map(|(s, e)| {
            let ids: Vec<usize> = decisions
                .iter()
                .enumerate()
                .filter(|(_, d)| d.start_ms * TICKS_PER_MS < e.0 && d.end_ms * TICKS_PER_MS > s.0)
                .map(|(i, _)| i)
                .collect();
            let reason = ids
                .iter()
                .map(|&i| decisions[i].kind)
                .max()
                .unwrap_or(RemovalReason::Silence);
            Removal {
                source_start: s,
                source_end: e,
                reason,
                decisions: ids,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cuts::{Preset, RealiseOptions};
    use crate::editorial::*;
    use rightkit_timeline::Fps;
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as TSCHEMA,
    };

    const HEX: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

    fn fps() -> Fps {
        Fps::new(30, 1).unwrap()
    }

    /// Builds synthetic transcripts: 300 ms words, 60 ms between them.
    struct B {
        t: u64,
        words: Vec<Word>,
    }

    impl B {
        fn new() -> Self {
            Self {
                t: 500,
                words: Vec::new(),
            }
        }

        fn say(mut self, text: &str) -> Self {
            for w in text.split_whitespace() {
                self.words.push(Word {
                    text: w.into(),
                    start_ms: self.t,
                    end_ms: self.t + 300,
                    confidence: None,
                    end_source: EndSource::Model,
                });
                self.t += 360;
            }
            self
        }

        fn pause(mut self, ms: u64) -> Self {
            self.t += ms;
            self
        }

        fn build(self) -> Transcript {
            let duration_ms = self.t + 500;
            let mut vad: Vec<Span> = Vec::new();
            for x in &self.words {
                match vad.last_mut() {
                    Some(l) if x.start_ms - l.end_ms < 150 => l.end_ms = x.end_ms,
                    _ => vad.push(Span {
                        start_ms: x.start_ms,
                        end_ms: x.end_ms,
                    }),
                }
            }
            Transcript {
                schema: TSCHEMA.into(),
                source_blake3: HEX.into(),
                language: "en".into(),
                duration_ms,
                words: self.words,
                vad,
                model: ModelRef {
                    id: "m".into(),
                    revision: "r".into(),
                    backend: "synthetic".into(),
                },
            }
        }
    }

    fn plan_of(t: &Transcript, env: Option<&[f32]>, cfg: &EditorialConfig) -> EditorialPlan {
        analyze(t, env, cfg, fps()).unwrap()
    }

    fn kinds(p: &EditorialPlan) -> Vec<ItemKind> {
        p.items.iter().map(|i| i.kind).collect()
    }

    fn of_kind(p: &EditorialPlan, k: ItemKind) -> Vec<&EditorialItem> {
        p.items.iter().filter(|i| i.kind == k).collect()
    }

    fn texts(t: &Transcript, r: &ResolvedEdit) -> String {
        r.cut_plan
            .kept_words
            .iter()
            .map(|&i| t.words[i].text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn kept_ms(r: &ResolvedEdit) -> i64 {
        r.cut_plan
            .kept
            .iter()
            .map(|k| k.end_ms() - k.start_ms())
            .sum()
    }

    /// Kept words sit whole inside kept ranges; removed words never leak in.
    fn assert_words_intact(r: &ResolvedEdit, t: &Transcript) {
        let kept: Vec<(i64, i64)> = r
            .cut_plan
            .kept
            .iter()
            .map(|k| (k.start_ms(), k.end_ms()))
            .collect();
        for (i, w) in t.words.iter().enumerate() {
            let (s, e) = (w.start_ms as i64, w.end_ms as i64);
            let inside = kept.iter().any(|&(a, b)| s >= a && e <= b);
            let overlaps = kept.iter().any(|&(a, b)| s < b && e > a);
            if r.cut_plan.kept_words.contains(&i) {
                assert!(inside, "kept word {:?} not whole in {kept:?}", w.text);
            } else {
                assert!(!overlaps, "removed word {:?} leaks into {kept:?}", w.text);
            }
        }
    }

    fn resolve(
        p: &EditorialPlan,
        t: &Transcript,
        env: Option<&[f32]>,
        rv: &Review,
    ) -> ResolvedEdit {
        p.resolve(t, env, rv, &RealiseOptions::default()).unwrap()
    }

    /// Per-10 ms envelope: `floor` everywhere, `level(i)` over word i.
    fn envelope(t: &Transcript, floor: f32, level: impl Fn(usize) -> f32) -> Vec<f32> {
        let mut e = vec![floor; (t.duration_ms / 10) as usize + 1];
        for (i, w) in t.words.iter().enumerate() {
            for f in (w.start_ms / 10)..(w.end_ms / 10) {
                e[f as usize] = level(i);
            }
        }
        e
    }

    #[test]
    fn silence_items_shorten_pauses_and_reject_restores_them() {
        let t = B::new()
            .say("Hello there")
            .pause(2000)
            .say("friends.")
            .build();
        let cfg = EditorialConfig::tight();
        let p = plan_of(&t, None, &cfg);
        let sil = of_kind(&p, ItemKind::Silence);
        assert!(!sil.is_empty());
        assert!(sil
            .iter()
            .all(|i| i.tier == Tier::Auto && i.category() == Category::Pause));
        let all = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&all, &t);
        let none = resolve(&p, &t, None, &Review::reject_all(&p));
        assert_words_intact(&none, &t);
        assert!(kept_ms(&none) > kept_ms(&all) + 1500);
        // Reject only the long inter-word pause: it comes back, the rest stays cut.
        let mid = sil
            .iter()
            .find(|i| {
                i.evidence
                    .notes
                    .iter()
                    .any(|n| n == "between words" && i.end_ms - i.start_ms > 1000)
            })
            .unwrap();
        let mut rv = Review::new();
        rv.reject(&mid.id);
        let part = resolve(&p, &t, None, &rv);
        assert_words_intact(&part, &t);
        assert!(kept_ms(&part) > kept_ms(&all) + 1000);
        assert!(kept_ms(&part) < kept_ms(&none));
        let out = part.outcomes.iter().find(|o| o.item_id == mid.id).unwrap();
        assert!(!out.accepted && out.action_indices.is_empty());
    }

    #[test]
    fn long_pause_item_when_silence_removal_is_off() {
        let t = B::new().say("One two").pause(3500).say("three.").build();
        let mut cfg = EditorialConfig::natural();
        cfg.cuts.remove_silence = false;
        let p = plan_of(&t, None, &cfg);
        let lp = of_kind(&p, ItemKind::LongPause);
        assert_eq!(lp.len(), 1);
        let r = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&r, &t);
        assert!(kept_ms(&r) < t.duration_ms as i64 - 2500);
        assert!(r
            .outcomes
            .iter()
            .any(|o| o.item_id == lp[0].id && o.removed_ms > 2500));
    }

    #[test]
    fn breath_in_a_gap_is_removed_and_levels_are_evidence() {
        let t = B::new()
            .say("This is the first part of it")
            .pause(1200)
            .say("and this is the second.")
            .build();
        let gap_start = t.words[6].end_ms;
        let mut env = envelope(&t, 0.01, |_| 0.5);
        for f in ((gap_start + 400) / 10)..((gap_start + 850) / 10) {
            env[f as usize] = 0.15;
        }
        let mut cfg = EditorialConfig::natural();
        cfg.cuts.remove_silence = false;
        let p = plan_of(&t, Some(&env), &cfg);
        let b = of_kind(&p, ItemKind::Breath);
        assert_eq!(b.len(), 1, "{:?}", kinds(&p));
        assert_eq!(b[0].tier, Tier::Auto);
        assert!(b[0].evidence.signals["breath_ms"] >= 400.0);
        assert!(b[0].start_ms as u64 >= gap_start && b[0].end_ms as u64 <= t.words[7].start_ms);
        let r = resolve(&p, &t, Some(&env), &Review::new());
        assert_words_intact(&r, &t);
        assert!(
            r.cut_plan
                .kept
                .iter()
                .all(|k| k.end_ms() <= gap_start as i64 + 420
                    || k.start_ms() >= gap_start as i64 + 780),
            "{:?}",
            r.cut_plan.kept
        );
        let o = r.outcomes.iter().find(|o| o.item_id == b[0].id).unwrap();
        assert!(o.accepted && o.removed_ms >= 400 && !o.action_indices.is_empty());
        assert!(o.action_indices.iter().all(|&i| i < r.group.actions.len()));
        // A short breath is only suggested.
        let mut env2 = envelope(&t, 0.01, |_| 0.5);
        for f in ((gap_start + 400) / 10)..((gap_start + 660) / 10) {
            env2[f as usize] = 0.15;
        }
        let p2 = plan_of(&t, Some(&env2), &cfg);
        let b2 = of_kind(&p2, ItemKind::Breath);
        assert_eq!(b2.len(), 1);
        assert_eq!(b2[0].tier, Tier::Suggest);
        let r2 = resolve(&p2, &t, Some(&env2), &Review::new());
        assert!(kept_ms(&r2) > kept_ms(&r));
        // No envelope, no breath items.
        assert!(of_kind(&plan_of(&t, None, &cfg), ItemKind::Breath).is_empty());
    }

    #[test]
    fn quiet_runs_are_low_energy_or_off_mic() {
        let t = B::new()
            .say("We start with a clear strong sentence here")
            .say("honestly I think maybe so")
            .say("and then we finish the main point loudly.")
            .build();
        let quiet = 7..12;
        let off = envelope(&t, 0.01, |i| if quiet.contains(&i) { 0.1 } else { 0.5 });
        let mid = envelope(&t, 0.01, |i| if quiet.contains(&i) { 0.2 } else { 0.5 });
        let mut cfg = EditorialConfig::tight();
        cfg.cuts.remove_silence = false;
        let p = plan_of(&t, Some(&off), &cfg);
        let om = of_kind(&p, ItemKind::OffMic);
        assert_eq!(om.len(), 1, "{:?}", kinds(&p));
        assert_eq!(om[0].evidence.word_range, Some([7, 12]));
        assert_eq!(om[0].tier, Tier::Suggest);
        let p2 = plan_of(&t, Some(&mid), &cfg);
        assert_eq!(of_kind(&p2, ItemKind::LowEnergy).len(), 1);
        assert!(of_kind(&p2, ItemKind::OffMic).is_empty());
        // Suggestions stay out until accepted.
        let r = resolve(&p, &t, Some(&off), &Review::new());
        assert!(texts(&t, &r).contains("honestly"));
        let mut rv = Review::new();
        rv.accept(&om[0].id);
        let r = resolve(&p, &t, Some(&off), &rv);
        assert_words_intact(&r, &t);
        let s = texts(&t, &r);
        assert!(!s.contains("honestly") && s.contains("loudly."));
    }

    #[test]
    fn repetitions_keep_the_last_copy_but_not_emphasis() {
        let t = B::new()
            .say("I I want to go and we should we should leave now it is very very good")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let reps = of_kind(&p, ItemKind::Repetition);
        assert_eq!(
            reps.len(),
            2,
            "{:?}",
            p.items.iter().map(|i| &i.evidence.text).collect::<Vec<_>>()
        );
        let r = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&r, &t);
        let s = texts(&t, &r);
        assert!(s.starts_with("I want to go and we should leave"), "{s}");
        assert!(s.contains("very very"));
    }

    #[test]
    fn stutters_are_removed() {
        let t = B::new()
            .say("this is th- the best way and b b but it works")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let st = of_kind(&p, ItemKind::Stutter);
        assert_eq!(st.len(), 2, "{:?}", kinds(&p));
        let r = resolve(&p, &t, None, &Review::new());
        assert_eq!(texts(&t, &r), "this is the best way and but it works");
    }

    #[test]
    fn self_correction_drops_the_abandoned_clause() {
        let t = B::new()
            .say("yesterday we go\u{2014} we went to the store.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let sc = of_kind(&p, ItemKind::SelfCorrection);
        assert_eq!(sc.len(), 1, "{:?}", kinds(&p));
        assert_eq!(sc[0].tier, Tier::Auto);
        assert_eq!(sc[0].evidence.kept_text.as_deref(), Some("we went"));
        let r = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&r, &t);
        assert_eq!(texts(&t, &r), "yesterday we went to the store.");
        // A spoken cue with a substitution is only a suggestion.
        let t2 = B::new()
            .say("then go left I mean right at the light.")
            .build();
        let p2 = plan_of(&t2, None, &EditorialConfig::natural());
        let sc2 = of_kind(&p2, ItemKind::SelfCorrection);
        assert_eq!(sc2.len(), 1, "{:?}", kinds(&p2));
        assert_eq!(sc2[0].tier, Tier::Suggest);
        let mut rv = Review::new();
        rv.accept(&sc2[0].id);
        assert_eq!(
            texts(&t2, &resolve(&p2, &t2, None, &rv)),
            "then go right at the light."
        );
    }

    #[test]
    fn false_start_needs_a_complete_replacement() {
        let t = B::new()
            .say("So the thing is\u{2014} okay here is the real point today.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let fs = of_kind(&p, ItemKind::FalseStart);
        assert_eq!(fs.len(), 1, "{:?}", kinds(&p));
        assert_eq!(
            fs[0].tier,
            Tier::Suggest,
            "four abandoned words are only suggested"
        );
        assert!(texts(&t, &resolve(&p, &t, None, &Review::new())).starts_with("So the thing"));
        let mut rv = Review::new();
        rv.accept(&fs[0].id);
        let r = resolve(&p, &t, None, &rv);
        assert_words_intact(&r, &t);
        assert_eq!(texts(&t, &r), "okay here is the real point today.");
        // A short abandoned start is automatic; no replacement means no item.
        let t2 = B::new().say("Well\u{2014} here is the real point.").build();
        let p2 = plan_of(&t2, None, &EditorialConfig::natural());
        assert_eq!(of_kind(&p2, ItemKind::FalseStart)[0].tier, Tier::Auto);
        let t3 = B::new().say("So the thing is\u{2014} okay.").build();
        assert!(of_kind(
            &plan_of(&t3, None, &EditorialConfig::natural()),
            ItemKind::FalseStart
        )
        .is_empty());
    }

    const TAKE_A: &str = "So today I want to talk about editing.";
    const TAKE_B: &str = "So today I want to talk about editing videos fast.";

    #[test]
    fn a_later_take_cut_off_mid_sentence_loses_to_the_earlier_complete_take() {
        let full = "Welcome to the channel and today we are going to learn editing.";
        let cut = "Welcome to the channel and today we are going to";
        let t = B::new().say(full).pause(800).say(cut).build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let g = &p.take_groups[0];
        assert_eq!(g.chosen, 0, "{g:#?}");
        assert!(g.takes[0].complete && !g.takes[1].complete);
        assert!(g.takes[1].explanation.iter().any(|e| e.contains("cut off")));
        let res = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&res, &t);
        // A broken later take is only suggested for cutting (#96), so default review keeps it after the winner.
        assert!(texts(&t, &res).starts_with(full), "{}", texts(&t, &res));
        // The cut engine alone would have kept the truncated take.
        let base =
            crate::cuts::plan_cuts(&t, None, &crate::cuts::CutConfig::natural(), fps()).unwrap();
        assert!(base.kept_words.iter().all(|&i| i >= 12));
        // With the policy off, the last take wins as before.
        let mut cfg = EditorialConfig::natural();
        cfg.retake.prefer_complete = false;
        let p2 = plan_of(&t, None, &cfg);
        assert_eq!(p2.take_groups[0].chosen, 1);
    }

    #[test]
    fn three_takes_keep_the_best_complete_one_and_use_energy_when_known() {
        let a = "The best editing tip is to cut every pause.";
        let b = "The best editing tip is to cut every";
        let c = "The best editing tip is to cut every pause hard.";
        let t = B::new().say(a).pause(700).say(b).pause(700).say(c).build();
        // Take C is delivered much more quietly than take A.
        let env = envelope(&t, 0.01, |i| if i >= 17 { 0.2 } else { 0.5 });
        let p = plan_of(&t, Some(&env), &EditorialConfig::natural());
        let g = &p.take_groups[0];
        assert_eq!(g.takes.len(), 3);
        assert!(!g.takes[1].complete);
        assert!(g.takes[0].scores.contains_key("energy"));
        assert_ne!(g.chosen, 1);
        assert!(g.takes[g.chosen].complete);
        let res = resolve(&p, &t, Some(&env), &Review::new());
        assert_words_intact(&res, &t);
        let s = texts(&t, &res);
        // The chosen complete take is kept. A broken later take (B) is only suggested
        // for cutting (#96), so default review keeps it after a winner that precedes it.
        assert!(s == c || s.starts_with(a), "{s}");
        for pick in 0..3 {
            let mut rv = Review::new();
            rv.pick_take(&p, &g.id, pick).unwrap();
            let r = resolve(&p, &t, Some(&env), &rv);
            assert_words_intact(&r, &t);
            let want = [a, b, c][pick];
            assert_eq!(texts(&t, &r), want);
        }
    }

    #[test]
    fn spoken_cue_removes_the_abandoned_attempt() {
        let t = B::new()
            .say("I think the first idea is weak. Let me start over.")
            .pause(500)
            .say("The first idea is strong enough.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let m = of_kind(&p, ItemKind::MarkedRetake);
        assert_eq!(m.len(), 1, "{:?}", kinds(&p));
        assert_eq!(m[0].tier, Tier::Auto);
        let res = resolve(&p, &t, None, &Review::new());
        assert_words_intact(&res, &t);
        assert_eq!(texts(&t, &res), "The first idea is strong enough.");
        // A cue with no similar restart is a suggestion.
        let t2 = B::new()
            .say("Prices are going up this year. Scratch that.")
            .pause(500)
            .say("Completely different topic follows now.")
            .build();
        let p2 = plan_of(&t2, None, &EditorialConfig::natural());
        assert_eq!(of_kind(&p2, ItemKind::MarkedRetake)[0].tier, Tier::Suggest);
    }

    #[test]
    fn beats_label_hook_setup_point_example_and_cta() {
        let t = B::new()
            .say("Stop making this editing mistake?")
            .pause(900)
            .say("Today I am going to show you three quick tips.")
            .pause(900)
            .say("Because the key is to cut every single pause.")
            .pause(900)
            .say("For example imagine a video full of long pauses.")
            .pause(900)
            .say("Subscribe and follow for more tips.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let labels: Vec<BeatLabel> = p.beats.iter().map(|b| b.label).collect();
        assert_eq!(
            labels,
            vec![
                BeatLabel::Hook,
                BeatLabel::Setup,
                BeatLabel::Point,
                BeatLabel::Example,
                BeatLabel::Cta
            ],
            "{:#?}",
            p.beats
        );
        assert!(p.beats[0].hook_score.is_some_and(|s| s > 0.6));
        assert!(p.beats[4].cues.iter().any(|c| c == "subscribe"));
        assert!(p
            .beats
            .windows(2)
            .all(|w| w[0].word_range[1] == w[1].word_range[0]));
        // Items point at the beat they fall in.
        assert!(p.items.iter().all(|i| i.beat_id.is_some()));
    }

    #[test]
    fn review_overrides_defaults_and_outcomes_map_to_actions() {
        let t = B::new()
            .say("So um we begin and and then we go")
            .pause(1500)
            .say("home.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        let f = of_kind(&p, ItemKind::Filler)[0].id.clone();
        let rep = of_kind(&p, ItemKind::Repetition)[0].id.clone();
        let mut rv = Review::new();
        rv.reject(&f);
        let res = resolve(&p, &t, None, &rv);
        let s = texts(&t, &res);
        assert!(s.contains("um") && !s.contains("and and"), "{s}");
        for o in &res.outcomes {
            if o.item_id == f {
                assert!(!o.accepted && o.removed_ms == 0);
            }
            if o.item_id == rep {
                assert!(o.accepted && o.removed_ms > 0 && !o.action_indices.is_empty());
            }
            assert!(o
                .action_indices
                .iter()
                .all(|&i| i < res.group.actions.len()));
        }
        let mut bad = Review::new();
        bad.accept("ed-missing");
        assert_eq!(
            p.resolve(&t, None, &bad, &RealiseOptions::default())
                .unwrap_err(),
            EditorialError::UnknownItem("ed-missing".into())
        );
        let mut other = t.clone();
        other.source_blake3 = "ab".repeat(32);
        assert!(matches!(
            p.resolve(&other, None, &Review::new(), &RealiseOptions::default()),
            Err(EditorialError::SourceMismatch { .. })
        ));
    }

    #[test]
    fn covered_items_fold_into_the_item_that_removes_their_words() {
        let t = B::new()
            .say(TAKE_A)
            .pause(700)
            .say("So um today I want to talk about editing videos fast.")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());
        assert!(
            of_kind(&p, ItemKind::Filler)
                .iter()
                .all(|f| f.covered_by.is_some()),
            "{:#?}",
            p.items
                .iter()
                .map(|i| (i.kind, &i.evidence.text, &i.covered_by))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn analysis_is_deterministic_and_round_trips() {
        let t = B::new()
            .say("So um I I think we go\u{2014} we went home.")
            .pause(900)
            .say(TAKE_A)
            .pause(700)
            .say(TAKE_B)
            .build();
        let cfg = EditorialConfig::tight();
        let a = plan_of(&t, None, &cfg);
        let b = plan_of(&t, None, &cfg);
        assert_eq!(a, b);
        assert_eq!(a.to_json(), b.to_json());
        let back: EditorialPlan = serde_json::from_slice(&a.to_json()).unwrap();
        assert_eq!(back, a);
        let ids: std::collections::BTreeSet<_> = a.items.iter().map(|i| &i.id).collect();
        assert_eq!(ids.len(), a.items.len());
        assert!(a.items.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
        for kind in [
            ItemKind::Silence,
            ItemKind::Filler,
            ItemKind::Repetition,
            ItemKind::SelfCorrection,
            ItemKind::Retake,
        ] {
            assert!(
                kinds(&a).contains(&kind),
                "{kind:?} missing: {:?}",
                kinds(&a)
            );
        }
        let r = resolve(&a, &t, None, &Review::new());
        assert_words_intact(&r, &t);
        assert!(r.time_map.output_frames() > 0);
    }

    #[test]
    fn punchy_is_tighter_than_tight_and_trims_every_breath() {
        let t = B::new()
            .say("This is a pretty normal sentence")
            .pause(450)
            .say("with a pause in it")
            .pause(450)
            .say("and another one.")
            .build();
        let tight = resolve(
            &plan_of(&t, None, &EditorialConfig::tight()),
            &t,
            None,
            &Review::new(),
        );
        let punchy = resolve(
            &plan_of(&t, None, &EditorialConfig::punchy()),
            &t,
            None,
            &Review::new(),
        );
        assert_words_intact(&punchy, &t);
        assert!(
            kept_ms(&punchy) < kept_ms(&tight),
            "{} !< {}",
            kept_ms(&punchy),
            kept_ms(&tight)
        );
        let c = EditorialConfig::for_preset(Preset::Punchy);
        assert_eq!(c.cuts.preset, Preset::Punchy);
        assert!(c.cuts.max_pause_ms < EditorialConfig::tight().cuts.max_pause_ms);
        assert!(c.cuts.lead_in_ms < EditorialConfig::tight().cuts.lead_in_ms);
        assert!(c.dead_air.breath_min_ms < EditorialConfig::tight().dead_air.breath_min_ms);
        // A 180 ms breath: ignored by tight, auto-removed by punchy.
        let t = B::new()
            .say("This is the first part of it")
            .pause(900)
            .say("and this is the second.")
            .build();
        let gs = t.words[6].end_ms;
        let mut env = envelope(&t, 0.01, |_| 0.5);
        for f in ((gs + 300) / 10)..((gs + 490) / 10) {
            env[f as usize] = 0.15;
        }
        assert!(of_kind(
            &plan_of(&t, Some(&env), &EditorialConfig::tight()),
            ItemKind::Breath
        )
        .is_empty());
        let pb = plan_of(&t, Some(&env), &EditorialConfig::punchy());
        let b = of_kind(&pb, ItemKind::Breath);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].tier, Tier::Auto);
    }

    fn marked_retakes(p: &EditorialPlan) -> Vec<&EditorialItem> {
        p.items
            .iter()
            .filter(|i| i.kind == ItemKind::MarkedRetake)
            .collect()
    }

    // Retake tier by similarity: an empty attempt is Auto at 0.8, a similar attempt is
    // Auto at 0.9, a dissimilar attempt is only a Suggest at 0.55.

    #[test]
    fn empty_attempt_retake_is_auto_cut_at_0_8() {
        // The cue opens the transcript, so there is no attempt before it.
        let t = B::new().say("take two we ship this today.").build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        let marked = marked_retakes(&p);
        assert_eq!(marked.len(), 1, "{:#?}", p.items);
        assert_eq!(marked[0].tier, Tier::Auto, "{:#?}", marked[0]);
        assert!(
            (marked[0].confidence - 0.8).abs() < 1e-6,
            "{}",
            marked[0].confidence
        );
        // Auto is accepted by default: the cue is removed and the restart kept.
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            "we ship this today."
        );
    }

    #[test]
    fn similar_attempt_retake_is_auto_cut_at_0_9() {
        // The restart repeats the abandoned attempt word for word (similarity 1.0).
        let t = B::new()
            .say("we ship this plan take two we ship this plan")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        let marked = marked_retakes(&p);
        assert_eq!(marked.len(), 1, "{:#?}", p.items);
        assert_eq!(marked[0].tier, Tier::Auto, "{:#?}", marked[0]);
        assert!(
            (marked[0].confidence - 0.9).abs() < 1e-6,
            "{}",
            marked[0].confidence
        );
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            "we ship this plan"
        );
    }

    #[test]
    fn dissimilar_attempt_retake_is_only_suggested_at_0_55() {
        // No shared words and a different first word: similarity 0 and not similar.
        let full = "red green blue take two cat dog fish";
        let t = B::new().say(full).build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        let marked = marked_retakes(&p);
        assert_eq!(marked.len(), 1, "{:#?}", p.items);
        assert_eq!(marked[0].tier, Tier::Suggest, "{:#?}", marked[0]);
        assert!(
            (marked[0].confidence - 0.55).abs() < 1e-6,
            "{}",
            marked[0].confidence
        );
        // A suggestion is not accepted by default, so nothing is removed.
        assert_eq!(texts(&t, &resolve(&p, &t, None, &Review::new())), full);
        // Accepting the suggestion removes the attempt and cue.
        let mut rv = Review::new();
        rv.accept(&marked[0].id);
        assert_eq!(texts(&t, &resolve(&p, &t, None, &rv)), "cat dog fish");
    }

    #[test]
    fn pause_only_break_in_a_correction_is_suggested() {
        // No cue and no dash: the only signal is a 400 ms pause after "the". The restart
        // "we ship this" is similar to "we ship the" (dice 0.67) but not identical, so the
        // correction is not a plain repetition.
        let t = B::new()
            .say("we ship the")
            .pause(400)
            .say("we ship this plan")
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        let corr: Vec<_> = p
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::SelfCorrection)
            .collect();
        assert_eq!(corr.len(), 1, "{:#?}", p.items);
        assert_eq!(corr[0].tier, Tier::Suggest, "{:#?}", corr[0]);
        assert!(
            corr[0]
                .evidence
                .notes
                .iter()
                .any(|n| n == "pause-only break"),
            "{:#?}",
            corr[0].evidence
        );
        // Default review keeps the abandoned clause; accepting cuts it.
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            "we ship the we ship this plan"
        );
        let mut rv = Review::new();
        rv.accept(&corr[0].id);
        assert_eq!(texts(&t, &resolve(&p, &t, None, &rv)), "we ship this plan");
    }

    #[test]
    fn broken_later_take_stays_a_suggestion_and_is_cut_only_when_accepted() {
        let full = "Welcome to the channel and today we are going to learn editing.";
        let cut = "Welcome to the channel and today we are going to";
        let t = B::new().say(full).pause(800).say(cut).build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        // The complete take is kept; the broken later take is emitted as a suggestion.
        let g = &p.take_groups[0];
        assert_eq!(g.chosen, 0, "{g:#?}");
        let broken = p
            .item(&g.takes[1].item_id)
            .expect("the broken take has a retake item");
        assert_eq!(broken.kind, ItemKind::Retake);
        assert_eq!(broken.tier, Tier::Suggest, "{broken:#?}");
        assert!(broken.reason.contains("suggested"), "{}", broken.reason);

        // Default review rejects suggestions: the broken take stays in the output.
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            format!("{full} {cut}")
        );

        // Accepting the suggestion cuts it, and the complete take survives intact.
        let mut rv = Review::new();
        rv.accept(&broken.id);
        assert_eq!(texts(&t, &resolve(&p, &t, None, &rv)), full);
    }

    #[test]
    fn self_talk_restart_is_cut_through_the_planner_and_the_restart_kept() {
        // "oops" is a strong cue that is not in the cue list, so only the self-talk rule
        // can remove the abandoned attempt before it.
        let restart = "we should ship this today.";
        let t = B::new()
            .say("I think the first idea is weak oops")
            .say(restart)
            .build();
        let p = plan_of(&t, None, &EditorialConfig::natural());

        let marked: Vec<_> = p
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::MarkedRetake)
            .collect();
        assert_eq!(marked.len(), 1, "{:#?}", p.items);
        assert_eq!(marked[0].tier, Tier::Auto);
        assert!(
            marked[0].reason.contains("abandoned attempt"),
            "{}",
            marked[0].reason
        );
        assert_eq!(texts(&t, &resolve(&p, &t, None, &Review::new())), restart);
    }

    /// "we ship this", an isolated "like" (pauses on both sides), "the plan"; the given
    /// confidence is set on "like" only.
    fn isolated_like(confidence: f32) -> Transcript {
        let mut t = B::new()
            .say("we ship this")
            .pause(300)
            .say("like")
            .pause(300)
            .say("the plan")
            .build();
        let i = t.words.iter().position(|w| w.text == "like").unwrap();
        t.words[i].confidence = Some(confidence);
        t
    }

    #[test]
    fn low_confidence_isolated_like_is_kept_and_listed_for_escalation() {
        let t = isolated_like(0.4);
        let p = plan_of(&t, None, &EditorialConfig::natural());

        // The gate vetoes the baseline filler: no filler item exists for "like".
        assert!(
            p.items.iter().all(|i| i.kind != ItemKind::Filler),
            "{:#?}",
            p.items
        );
        let esc: Vec<_> = p
            .retake_escalations
            .iter()
            .filter(|e| e.text == "like")
            .collect();
        assert_eq!(esc.len(), 1, "{:#?}", p.retake_escalations);
        assert_eq!(esc[0].rule, "soft_filler");
        assert!(esc[0].reason.contains("escalation"), "{}", esc[0].reason);
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            "we ship this like the plan"
        );
    }

    #[test]
    fn confident_isolated_like_is_cut() {
        let t = isolated_like(0.95);
        let p = plan_of(&t, None, &EditorialConfig::natural());

        assert!(
            p.retake_escalations.is_empty(),
            "{:#?}",
            p.retake_escalations
        );
        assert_eq!(
            texts(&t, &resolve(&p, &t, None, &Review::new())),
            "we ship this the plan"
        );
    }

    #[test]
    fn nothing_to_keep_is_an_error() {
        let t = B::new().build();
        assert!(analyze(&t, None, &EditorialConfig::tight(), fps()).is_err());
    }
}
