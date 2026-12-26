//! Candidate windows and the full scoring pipeline.
//!
//! Stages (the old 9-stage scorer, adapted from "accepted editorial candidates" to
//! "windows generated from the transcript"):
//! 1. segmentation: sentences (terminal punctuation, or a pause of at least
//!    `pause_boundary_ms`) and candidate windows of consecutive sentences, trimmed of
//!    leading/trailing fillers, never crossing a pause above `max_internal_pause_ms`;
//! 2. standalone-context validation (dangling opener rejects);
//! 3. hook / payoff (ending quality) / proof / value (incl. pacing) scored separately;
//! 4. duration fit against the primary platform (hard gate);
//! 5. visual support from a supplied reframe track, else neutral at Low confidence;
//! 6. platform fit and brand fit;
//! 7. ranking, overlap suppression and diversity clustering;
//! 8. a cheap preview (poster time + snippet);
//! 9. human selection: the result stays `proposed`; `selected_id` is always `None`.
//!
//! Every window starts at a word start and ends at a word end, so a proposed range is
//! never mid-word; the padded range stays inside the silence around those words.

use std::collections::BTreeSet;

use rightkit_transcript::{Transcript, Word};
use serde::{Deserialize, Serialize};

use crate::audio::{audio_adjustment, window_audio, AudioFeatures};
use crate::budget::BudgetReport;
use crate::config::ShortsProfile;
use crate::error::ShortsError;
use crate::score::*;

pub const PROPOSALS_SCHEMA: &str = "cutright.shorts.proposals.v1";

/// Optional upstream beat label (the old editorial candidate's `beat_label`): a
/// `"hook"` hint overlapping a window's opening sentence earns the hook-label signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeatHint {
    pub start_ms: u64,
    pub end_ms: u64,
    pub label: String,
}

pub struct ProposeInput<'a> {
    pub transcript: &'a Transcript,
    pub hints: &'a [BeatHint],
    /// Reframe-track samples in source time; `None` scores stage 5 neutrally.
    pub visual: Option<&'a [VisualPoint]>,
    /// Aspect ratios of the declared outputs, e.g. `["9:16"]`.
    pub target_aspects: Vec<String>,
    /// Measured loudness and laughter, measured upstream. `None` leaves ranking unchanged.
    pub audio: Option<&'a AudioFeatures>,
}

impl<'a> ProposeInput<'a> {
    pub fn new(transcript: &'a Transcript) -> Self {
        Self {
            transcript,
            hints: &[],
            visual: None,
            target_aspects: vec!["9:16".into()],
            audio: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    pub poster_ms: u64,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TruthfulnessNote {
    pub reorders_or_omits_material: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlatformFit {
    pub platform: String,
    pub duration_fit: f64,
    pub fits: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    /// Stable: `short-<start_ms>-<end_ms>`.
    pub id: String,
    pub rank: usize,
    pub source_blake3: String,
    /// Word-aligned range: first word start .. last word end (source ms).
    pub start_ms: u64,
    pub end_ms: u64,
    pub duration_ms: u64,
    /// Clip range with silence padding (inside the neighbouring pauses).
    pub clip_start_ms: u64,
    pub clip_end_ms: u64,
    /// Inclusive index range into `Transcript::words`.
    pub first_word: usize,
    pub last_word: usize,
    pub transcript: String,
    pub title: String,
    pub rationale: String,
    pub scores: ScoreBreakdown,
    pub standalone: StandaloneCheck,
    pub truthfulness: TruthfulnessNote,
    pub preview: Preview,
    pub platform_fit: Vec<PlatformFit>,
    pub diversity_cluster: String,
    /// Present when the moment came from the LLM ranker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<LlmEvidence>,
}

/// What the LLM said about a moment, kept beside the heuristic stage scores.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LlmEvidence {
    pub provider: String,
    pub model: String,
    pub score: f64,
    pub reason: String,
    /// The hook line the model quoted.
    pub hook_text: String,
    /// The quoted hook was found in the validated window.
    pub hook_verified: bool,
    pub start_sentence: String,
    pub end_sentence: String,
    /// Composite before blending with the model score.
    pub heuristic_composite: f64,
}

/// How the proposals were ranked, and why the heuristic scorer was used if it was.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RankingInfo {
    /// `"llm"` or `"heuristic"`.
    pub method: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// Why the heuristic scorer ran instead of the LLM (no key, provider error, ...).
    pub fallback_reason: Option<String>,
    pub llm_moments_returned: usize,
    pub llm_moments_accepted: usize,
    pub llm_rejections: Vec<String>,
    /// What the token budget did to the LLM request plan; absent on the heuristic path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_budget: Option<BudgetReport>,
}

impl RankingInfo {
    pub(crate) fn heuristic(reason: Option<String>) -> Self {
        Self {
            method: "heuristic".into(),
            provider: None,
            model: None,
            fallback_reason: reason,
            llm_moments_returned: 0,
            llm_moments_accepted: 0,
            llm_rejections: Vec::new(),
            prompt_budget: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RejectedWindow {
    pub start_ms: u64,
    pub end_ms: u64,
    pub stage: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Proposals {
    pub schema: String,
    /// Always `"proposed"`: the pipeline never selects.
    pub status: String,
    pub selected_id: Option<String>,
    pub profile_version: u32,
    pub platform: String,
    pub source_blake3: String,
    pub windows_considered: usize,
    /// True when the window cap ended the search before every sentence was considered.
    #[serde(default)]
    pub windows_truncated: bool,
    pub suppressed_overlap: usize,
    pub rejected_total: usize,
    /// First `max_reported_rejections` distinct rejections.
    pub rejected: Vec<RejectedWindow>,
    pub ranking: RankingInfo,
    pub proposals: Vec<Proposal>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Sentence {
    pub(crate) first: usize,
    pub(crate) last: usize,
}

pub(crate) fn is_filler(w: &Word, profile: &ShortsProfile) -> bool {
    let n = norm_word(&w.text);
    profile.fillers.contains(&n)
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', ')', ']', '\u{201d}'])
        .ends_with(['.', '?', '!', '\u{2026}'])
}

pub(crate) fn sentences(words: &[Word], profile: &ShortsProfile) -> Vec<Sentence> {
    let mut out = Vec::new();
    let mut first = 0usize;
    for i in 0..words.len() {
        let boundary = i + 1 == words.len()
            || ends_sentence(&words[i].text)
            || words[i + 1].start_ms.saturating_sub(words[i].end_ms) as i64
                >= profile.windows.pause_boundary_ms;
        if boundary {
            out.push(Sentence { first, last: i });
            first = i + 1;
        }
    }
    out
}

pub(crate) fn trimmed_range(
    s: Sentence,
    words: &[Word],
    profile: &ShortsProfile,
) -> Option<(usize, usize)> {
    let first = (s.first..=s.last).find(|&i| !is_filler(&words[i], profile))?;
    let last = (s.first..=s.last)
        .rev()
        .find(|&i| !is_filler(&words[i], profile))?;
    Some((first, last))
}

fn join(words: &[Word]) -> String {
    words
        .iter()
        .map(|w| w.text.trim())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A title from the transcript: the sentence in the window with the most hook cues
/// (earliest on ties), fillers and a dangling opener dropped, trailing punctuation
/// removed (a question mark is kept), cut to `title.max_chars` at a word boundary.
fn suggest_title(words: &[Word], sents: &[Sentence], profile: &ShortsProfile) -> String {
    let mut best: Option<(usize, String)> = None;
    for s in sents {
        let sw: Vec<&Word> = words[s.first..=s.last]
            .iter()
            .filter(|w| !is_filler(w, profile))
            .collect();
        if sw.is_empty() {
            continue;
        }
        let text = sw
            .iter()
            .map(|w| w.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let cues = contains_cue(&text.to_lowercase(), &profile.hook_cues).len();
        if best.as_ref().is_none_or(|(c, _)| cues > *c) {
            best = Some((cues, text));
        }
    }
    let Some((_, mut text)) = best else {
        return String::new();
    };
    // Drop leading dangling openers ("so the first thing..." -> "the first thing...").
    while let Some(first) = first_word(&text) {
        if profile.dangling_openers.contains(&first) && text.split_whitespace().count() > 3 {
            text = text
                .split_whitespace()
                .skip(1)
                .collect::<Vec<_>>()
                .join(" ");
        } else {
            break;
        }
    }
    let question = text.trim_end().ends_with('?');
    let mut t = text
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '\u{2026}'])
        .trim()
        .to_string();
    let max = profile.title.max_chars;
    let reserve = usize::from(question);
    if t.chars().count() + reserve > max {
        let mut cut = String::new();
        for w in t.split_whitespace() {
            let next = if cut.is_empty() {
                w.to_string()
            } else {
                format!("{cut} {w}")
            };
            if next.chars().count() + reserve > max {
                break;
            }
            cut = next;
        }
        t = cut;
    }
    let mut chars = t.chars();
    let mut title = match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => return String::new(),
    };
    if question {
        title.push('?');
    }
    title
}

pub(crate) struct Ctx<'a> {
    pub input: &'a ProposeInput<'a>,
    pub profile: &'a ShortsProfile,
    pub sents: Vec<Sentence>,
}

/// Scores one window (sentences `si..=sj`, words `first..=last`). The hard gates
/// (standalone context, duration) come back as a rejection.
pub(crate) fn score_window(
    cx: &Ctx<'_>,
    si: usize,
    sj: usize,
    first: usize,
    last: usize,
) -> Result<Proposal, RejectedWindow> {
    let (profile, tr) = (cx.profile, cx.input.transcript);
    let words = &tr.words;
    let primary = profile.primary();
    let (start, end) = (words[first].start_ms, words[last].end_ms);
    let dur = (end - start) as i64;
    let slice = &words[first..=last];
    let text = join(slice);
    let reject = |stage: &str, reason: String| RejectedWindow {
        start_ms: start,
        end_ms: end,
        stage: stage.into(),
        reason,
    };
    let standalone = validate_standalone(&text, profile);
    if !standalone.passed {
        return Err(reject("standalone_context", standalone.reasons.join("; ")));
    }
    let duration_fit = score_duration_fit(dur, primary);
    if duration_fit.value <= 0.0 {
        return Err(reject("duration_fit", duration_fit.rationale));
    }
    let refs: Vec<&Word> = slice.iter().collect();
    let fillers = refs.iter().filter(|w| is_filler(w, profile)).count();
    let open_end = words[cx.sents[si].last].end_ms;
    let labeled = cx
        .input
        .hints
        .iter()
        .any(|h| h.label == "hook" && h.start_ms < open_end && h.end_ms > start);
    let visual = cx.input.visual.map(|pts| {
        pts.iter()
            .filter(|p| p.source_ms >= start && p.source_ms < end)
            .collect::<Vec<_>>()
    });
    let partial = ScoreBreakdown {
        hook: score_hook(&text, labeled, profile),
        payoff: score_payoff(&text, profile),
        proof: score_proof(&text, profile),
        value: score_value(&refs, fillers, dur, profile),
        duration_fit,
        visual_support: score_visual_support(visual.as_deref(), &profile.visual_support),
        platform_fit: score_platform_fit(&cx.input.target_aspects),
        brand_fit: score_brand_fit(&text, profile),
        composite: 0.0,
    };
    let heuristic_composite = composite_score(&partial, &profile.weights);
    let (composite, audio_note) = match cx.input.audio {
        Some(features) => {
            let adjustment = audio_adjustment(&window_audio(features, start, end), &profile.audio);
            (
                q6((heuristic_composite + adjustment.delta).clamp(0.0, 1.0)),
                Some(adjustment.rationale),
            )
        }
        None => (heuristic_composite, None),
    };
    let scores = ScoreBreakdown {
        composite,
        ..partial
    };

    // Silence padding, never past halfway to the neighbouring word.
    let prev_end = if first == 0 {
        0
    } else {
        words[first - 1].end_ms
    };
    let next_start = words.get(last + 1).map_or(tr.duration_ms, |w| w.start_ms);
    let pad = profile.windows.pad_ms.max(0) as u64;
    let clip_start = start - pad.min((start - prev_end) / 2);
    let clip_end = end + pad.min((next_start - end) / 2);

    let pauses: u64 = (first..last)
        .map(|k| words[k + 1].start_ms.saturating_sub(words[k].end_ms))
        .filter(|g| *g as i64 >= profile.windows.pause_boundary_ms / 3)
        .sum();
    let truthfulness = TruthfulnessNote {
        reorders_or_omits_material: false,
        note: format!(
            "one contiguous source range; nothing is reordered. A tight cut may drop \
             {fillers} filler word(s) and up to {pauses}ms of pauses inside it; the \
             cut plan lists every removal"
        ),
    };
    let poster_ms = slice
        .iter()
        .filter(|w| w.start_ms - start <= 2_000)
        .max_by(|a, b| {
            let c = |w: &Word| {
                w.confidence
                    .map_or(profile.assumed_word_confidence, f64::from)
            };
            c(a).total_cmp(&c(b))
        })
        .map_or(start, |w| w.start_ms);
    let preview = Preview {
        poster_ms,
        snippet: text
            .split_whitespace()
            .take(12)
            .collect::<Vec<_>>()
            .join(" "),
    };
    let platform_fit = profile
        .platforms
        .iter()
        .map(|p| {
            let s = score_duration_fit(dur, p);
            PlatformFit {
                platform: p.id.clone(),
                duration_fit: s.value,
                fits: s.value > 0.0,
            }
        })
        .collect();
    let mut rationale = format!(
        "hook {:.2}, payoff {:.2}, proof {:.2}, value {:.2}, duration_fit {:.2}, \
         visual_support {:.2}, platform_fit {:.2}, brand_fit {:.2} -> composite {composite:.2}",
        scores.hook.value,
        scores.payoff.value,
        scores.proof.value,
        scores.value.value,
        scores.duration_fit.value,
        scores.visual_support.value,
        scores.platform_fit.value,
        scores.brand_fit.value,
    );
    if let Some(note) = audio_note {
        rationale.push_str("; ");
        rationale.push_str(&note);
    }
    Ok(Proposal {
        id: format!("short-{start}-{end}"),
        rank: 0,
        source_blake3: tr.source_blake3.clone(),
        start_ms: start,
        end_ms: end,
        duration_ms: end - start,
        clip_start_ms: clip_start,
        clip_end_ms: clip_end,
        first_word: first,
        last_word: last,
        title: suggest_title(words, &cx.sents[si..=sj], profile),
        transcript: text,
        rationale,
        scores,
        standalone,
        truthfulness,
        preview,
        platform_fit,
        diversity_cluster: String::new(),
        llm: None,
    })
}

/// Ranking, overlap suppression and diversity clustering over scored proposals.
/// Returns (selected proposals, overlap-suppressed count).
pub(crate) fn finish(
    mut scored: Vec<Proposal>,
    profile: &ShortsProfile,
    count: usize,
) -> (Vec<Proposal>, usize) {
    // Deterministic ranking: composite desc, then earlier start, then shorter.
    scored.sort_by(|a, b| {
        b.scores
            .composite
            .total_cmp(&a.scores.composite)
            .then(a.start_ms.cmp(&b.start_ms))
            .then(a.end_ms.cmp(&b.end_ms))
    });
    let mut kept: Vec<Proposal> = Vec::new();
    let mut suppressed = 0usize;
    for p in scored {
        let clash = kept.iter().any(|k| {
            let ov = k
                .end_ms
                .min(p.end_ms)
                .saturating_sub(k.start_ms.max(p.start_ms));
            ov as f64 / k.duration_ms.min(p.duration_ms).max(1) as f64
                > profile.dedupe.max_overlap_fraction
        });
        if clash {
            suppressed += 1;
        } else {
            kept.push(p);
        }
    }
    let texts: Vec<&str> = kept.iter().map(|p| p.transcript.as_str()).collect();
    let (cluster_of, selected) =
        cluster_and_select(&texts, profile.dedupe.diversity_similarity_threshold, count);
    let mut proposals = Vec::with_capacity(selected.len());
    for (rank, idx) in selected.into_iter().enumerate() {
        let mut p = kept[idx].clone();
        p.rank = rank + 1;
        p.diversity_cluster = format!("cluster-{:03}", cluster_of[idx]);
        proposals.push(p);
    }
    (proposals, suppressed)
}

/// Runs the heuristic pipeline and returns up to `count` proposals.
pub fn propose_shorts(
    input: &ProposeInput<'_>,
    profile: &ShortsProfile,
    count: usize,
) -> Result<Proposals, ShortsError> {
    propose_heuristic(input, profile, count, RankingInfo::heuristic(None))
}

pub(crate) fn propose_heuristic(
    input: &ProposeInput<'_>,
    profile: &ShortsProfile,
    count: usize,
    ranking: RankingInfo,
) -> Result<Proposals, ShortsError> {
    profile.validate()?;
    let tr = input.transcript;
    tr.validate()?;
    if let Some(features) = input.audio {
        features.validate()?;
    }
    let words = &tr.words;
    let primary = profile.primary();
    let cx = Ctx {
        input,
        profile,
        sents: sentences(words, profile),
    };

    let mut rejected: Vec<RejectedWindow> = Vec::new();
    let mut rejected_total = 0usize;
    let mut rejected_starts: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut windows_considered = 0usize;
    let mut windows_truncated = false;
    let mut scored: Vec<Proposal> = Vec::new();

    'outer: for i in 0..cx.sents.len() {
        let Some((first, _)) = trimmed_range(cx.sents[i], words, profile) else {
            continue;
        };
        for j in i..cx.sents.len() {
            if j > i {
                let pause = words[cx.sents[j].first]
                    .start_ms
                    .saturating_sub(words[cx.sents[j - 1].last].end_ms)
                    as i64;
                if pause > profile.windows.max_internal_pause_ms {
                    break;
                }
            }
            let Some((_, last)) = trimmed_range(cx.sents[j], words, profile) else {
                continue;
            };
            let dur = (words[last].end_ms - words[first].start_ms) as i64;
            if dur > primary.max_duration_ms {
                break;
            }
            if dur < primary.min_duration_ms {
                continue;
            }
            if windows_considered >= profile.windows.max_windows {
                windows_truncated = true;
                break 'outer;
            }
            windows_considered += 1;
            match score_window(&cx, i, j, first, last) {
                Ok(p) => scored.push(p),
                Err(r) => {
                    if rejected_starts.insert((first, r.stage.clone())) {
                        rejected_total += 1;
                        if rejected.len() < profile.max_reported_rejections {
                            rejected.push(r);
                        }
                    }
                }
            }
        }
    }

    let (proposals, suppressed_overlap) = finish(scored, profile, count);
    Ok(Proposals {
        schema: PROPOSALS_SCHEMA.into(),
        status: "proposed".into(),
        selected_id: None,
        profile_version: profile.profile_version,
        platform: profile.primary_platform.clone(),
        source_blake3: tr.source_blake3.clone(),
        windows_considered,
        windows_truncated,
        suppressed_overlap,
        rejected_total,
        rejected,
        ranking,
        proposals,
    })
}

#[cfg(test)]
mod tests {
    // Synthetic long-transcript checks for the shorts finder and the short builder.

    use crate::score::*;
    use crate::*;
    use rightkit_timeline::{Fps, SourceId, SourceInfo, Ticks, VideoStreamInfo};
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };

    const HEX: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

    fn word(text: &str, s: u64, e: u64) -> Word {
        Word {
            text: text.into(),
            start_ms: s,
            end_ms: e,
            confidence: Some(0.93),
            end_source: EndSource::Model,
        }
    }

    fn transcript(words: Vec<Word>) -> Transcript {
        let duration_ms = words.last().map_or(1000, |w| w.end_ms + 1500);
        let mut vad: Vec<Span> = Vec::new();
        for w in &words {
            match vad.last_mut() {
                Some(l) if w.start_ms - l.end_ms < 150 => l.end_ms = w.end_ms,
                _ => vad.push(Span {
                    start_ms: w.start_ms,
                    end_ms: w.end_ms,
                }),
            }
        }
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: HEX.into(),
            language: "en".into(),
            duration_ms,
            words,
            vad,
            model: ModelRef {
                id: "synthetic".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        }
    }

    /// Deterministic pseudo-random stream.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    const SUBJECTS: &[&str] = &[
        "the garden",
        "my camera",
        "this editor",
        "our budget",
        "the morning routine",
        "that old laptop",
        "your thumbnail",
        "the lighting",
        "a good microphone",
        "the schedule",
    ];
    const VERBS: &[&str] = &[
        "needs", "changes", "improves", "hides", "shows", "costs", "protects", "teaches",
    ];
    const OBJECTS: &[&str] = &[
        "more patience",
        "a clear plan",
        "fresh ideas",
        "better habits",
        "steady practice",
        "honest feedback",
        "simple tools",
        "careful notes",
    ];

    /// ~`minutes` of speech: unique-ish sentences at ~2.7 words/s, 250-900 ms pauses, a
    /// 5 s dead gap every 45 sentences, and a few planted sentences.
    fn long_transcript(minutes: u64) -> Transcript {
        let mut rng = Lcg(7);
        let mut words = Vec::new();
        let mut t = 500u64;
        let mut idx = 0u64;
        while t < minutes * 60_000 {
            idx += 1;
            let sentence = match idx {
                10 => "Did you know that nobody tells you the biggest mistake with lighting?"
                    .to_string(),
                11 => {
                    "The truth is that tested results show 40 percent better retention.".to_string()
                }
                12 => "That is why a simple routine wins in the end.".to_string(),
                _ => format!(
                    "{} {} {} and {} {} {}, which matters for episode {idx}.",
                    ["Today", "Often", "Honestly", "Usually"][rng.next(4) as usize],
                    SUBJECTS[rng.next(SUBJECTS.len() as u64) as usize],
                    VERBS[rng.next(VERBS.len() as u64) as usize],
                    SUBJECTS[rng.next(SUBJECTS.len() as u64) as usize],
                    VERBS[rng.next(VERBS.len() as u64) as usize],
                    OBJECTS[rng.next(OBJECTS.len() as u64) as usize],
                ),
            };
            let n_words = sentence.split_whitespace().count() as u64;
            for w in sentence.split_whitespace() {
                let len = 250 + 22 * w.len() as u64 + rng.next(60);
                words.push(word(w, t, t + len));
                t += len + 40;
            }
            let _ = n_words;
            t += 250 + rng.next(650);
            if idx.is_multiple_of(45) {
                t += 5_000;
            }
        }
        transcript(words)
    }

    fn run(tr: &Transcript, count: usize) -> Proposals {
        propose_shorts(&ProposeInput::new(tr), &ShortsProfile::default(), count).unwrap()
    }

    #[test]
    fn a_window_cap_that_ends_the_search_is_reported() {
        let tr = long_transcript(10);
        let mut profile = ShortsProfile::default();
        profile.windows.max_windows = 5;
        let out = propose_shorts(&ProposeInput::new(&tr), &profile, 8).unwrap();
        assert!(out.windows_truncated);
        assert_eq!(out.windows_considered, 5);
        assert!(!run(&tr, 8).windows_truncated);
    }

    #[test]
    fn proposals_are_word_aligned_scored_and_unselected() {
        let tr = long_transcript(10);
        assert!(tr.words.len() > 1000);
        let out = run(&tr, 8);
        assert_eq!(out.status, "proposed");
        assert_eq!(out.selected_id, None);
        assert!(out.windows_considered > 100, "{}", out.windows_considered);
        assert!(!out.proposals.is_empty() && out.proposals.len() <= 8);
        let profile = ShortsProfile::default();
        let primary = profile.primary();
        for (i, p) in out.proposals.iter().enumerate() {
            assert_eq!(p.rank, i + 1);
            // Range edges are exactly word edges, and the indices name those words.
            assert_eq!(p.start_ms, tr.words[p.first_word].start_ms);
            assert_eq!(p.end_ms, tr.words[p.last_word].end_ms);
            // Neither the range nor the padded clip range lands inside any word.
            for w in &tr.words {
                for edge in [p.start_ms, p.end_ms, p.clip_start_ms, p.clip_end_ms] {
                    assert!(
                        !(w.start_ms < edge && edge < w.end_ms),
                        "edge {edge} is mid-word ({}..{})",
                        w.start_ms,
                        w.end_ms
                    );
                }
            }
            assert!(p.clip_start_ms <= p.start_ms && p.clip_end_ms >= p.end_ms);
            let d = p.duration_ms as i64;
            assert!((primary.min_duration_ms..=primary.max_duration_ms).contains(&d));
            assert!(p.standalone.passed);
            assert!(p.scores.composite > 0.0 && p.scores.composite <= 1.0);
            assert!(!p.title.is_empty() && p.title.chars().count() <= profile.title.max_chars + 1);
            assert!(p.preview.poster_ms >= p.start_ms && p.preview.poster_ms <= p.end_ms);
            assert_eq!(p.platform_fit.len(), profile.platforms.len());
            assert!(p.id.starts_with("short-"));
        }
        // Ids unique; no heavy overlap among proposals.
        for (i, a) in out.proposals.iter().enumerate() {
            for b in &out.proposals[i + 1..] {
                assert_ne!(a.id, b.id);
                let ov = a
                    .end_ms
                    .min(b.end_ms)
                    .saturating_sub(a.start_ms.max(b.start_ms));
                assert!(
                    ov as f64 / a.duration_ms.min(b.duration_ms) as f64 <= 0.3,
                    "{} overlaps {}",
                    a.id,
                    b.id
                );
            }
        }
        assert!(
            out.suppressed_overlap > 0,
            "overlap suppression never fired"
        );
    }

    #[test]
    fn output_is_deterministic_and_round_trips_json() {
        let tr = long_transcript(4);
        let a = run(&tr, 5);
        let b = run(&tr, 5);
        assert_eq!(a, b);
        let json = serde_json::to_string_pretty(&a).unwrap();
        assert_eq!(serde_json::from_str::<Proposals>(&json).unwrap(), a);
    }

    #[test]
    fn planted_hook_and_proof_sentences_lead_their_window() {
        let tr = long_transcript(3);
        let out = run(&tr, 6);
        let top = &out.proposals[0];
        // Sentences 10-12 are the planted hook / proof / payoff run.
        assert!(
            top.transcript.contains("Did you know") || top.transcript.contains("tested results"),
            "top proposal missed the planted hook/proof: {}",
            top.transcript
        );
        assert!(top.scores.hook.value >= 0.8, "{:?}", top.scores.hook);
        assert!(top.scores.proof.value >= 0.5, "{:?}", top.scores.proof);
        assert_eq!(top.scores.hook.confidence, Confidence::High);
    }

    #[test]
    fn dangling_openers_are_rejected_not_proposed() {
        let tr = long_transcript(2);
        let out = run(&tr, 20);
        for p in &out.proposals {
            let first = p
                .transcript
                .split_whitespace()
                .next()
                .unwrap()
                .to_lowercase();
            assert!(!["and", "but", "so", "that", "it", "they"].contains(&first.trim_matches(',')));
        }
        // A transcript whose only usable window opens on "and" yields nothing.
        let mut words = Vec::new();
        let mut t = 0;
        for w in "And then the whole thing fell apart quickly while everyone watched in silence for a long time without saying a single word at all."
            .split_whitespace()
        {
            words.push(word(w, t, t + 500));
            t += 540;
        }
        let tr = transcript(words);
        let out = run(&tr, 5);
        assert!(out.proposals.is_empty());
        assert!(out
            .rejected
            .iter()
            .any(|r| r.stage == "standalone_context" && r.reason.contains("\"and\"")));
    }

    #[test]
    fn a_long_pause_ends_the_window() {
        let mut words = Vec::new();
        let mut t = 0u64;
        let say = |words: &mut Vec<Word>, t: &mut u64, text: &str| {
            for w in text.split_whitespace() {
                words.push(word(w, *t, *t + 450));
                *t += 480;
            }
        };
        say(&mut words, &mut t, "Here is the first complete thought about the garden, and it runs for a good while before ending properly.");
        t += 4_000;
        say(&mut words, &mut t, "Then the second thought about cameras begins after a long gap, and it also runs for quite some time here.");
        let tr = transcript(words);
        let out = run(&tr, 10);
        assert!(!out.proposals.is_empty());
        for p in &out.proposals {
            let gap_inside = (p.first_word..p.last_word)
                .any(|k| tr.words[k + 1].start_ms - tr.words[k].end_ms > 3_000);
            assert!(!gap_inside, "window spans the 4 s pause: {}", p.transcript);
        }
    }

    #[test]
    fn duplicate_takes_do_not_fill_every_slot() {
        // The same paragraph said three times: the diversity stage must keep one.
        let para = "Never skip the warm up routine because it protects your voice and your focus for hours, which is why it matters so much every single day.";
        let mut words = Vec::new();
        let mut t = 0u64;
        for _ in 0..3 {
            for w in para.split_whitespace() {
                words.push(word(w, t, t + 420));
                t += 450;
            }
            t += 2_500;
        }
        let tr = transcript(words);
        let mut profile = ShortsProfile::default();
        profile.dedupe.max_overlap_fraction = 1.0; // isolate clustering from overlap suppression
        let out = propose_shorts(&ProposeInput::new(&tr), &profile, 5).unwrap();
        let clusters: std::collections::BTreeSet<_> = out
            .proposals
            .iter()
            .map(|p| p.diversity_cluster.clone())
            .collect();
        assert!(!out.proposals.is_empty());
        assert!(
            clusters.len() * 2 <= out.proposals.len() + 1,
            "near-duplicates were not clustered: {} clusters for {} proposals",
            clusters.len(),
            out.proposals.len()
        );
    }

    #[test]
    fn visual_support_reads_a_track_and_stays_neutral_without_one() {
        let p = ShortsProfile::default();
        assert_eq!(score_visual_support(None, &p.visual_support).value, 0.5);
        assert_eq!(
            score_visual_support(None, &p.visual_support).confidence,
            Confidence::Low
        );
        assert_eq!(
            score_visual_support(Some(&[]), &p.visual_support).value,
            0.5
        );
        let pts: Vec<VisualPoint> = (0..10)
            .map(|i| VisualPoint {
                source_ms: i * 500,
                center_x: 0.4 + i as f64 * 0.02,
                center_y: 0.5,
                confidence: 0.9,
                gap: false,
                shot_boundary: i == 0,
            })
            .collect();
        let refs: Vec<&VisualPoint> = pts.iter().collect();
        let s = score_visual_support(Some(&refs), &p.visual_support);
        assert!(s.value > 0.5, "{s:?}");
        assert_eq!(s.confidence, Confidence::High);
    }

    #[test]
    fn visual_track_changes_the_proposal_score() {
        let tr = long_transcript(2);
        let base = run(&tr, 3);
        let pts: Vec<VisualPoint> = (0..2_400)
            .map(|i| VisualPoint {
                source_ms: i * 50,
                center_x: 0.5,
                center_y: 0.5,
                confidence: 0.95,
                gap: false,
                shot_boundary: false,
            })
            .collect();
        let mut input = ProposeInput::new(&tr);
        input.visual = Some(&pts);
        let with = propose_shorts(&input, &ShortsProfile::default(), 3).unwrap();
        assert_eq!(base.proposals[0].scores.visual_support.value, 0.5);
        assert_ne!(with.proposals[0].scores.visual_support.value, 0.5);
    }

    #[test]
    fn profile_json_round_trips_and_rejects_bad_windows() {
        let p = ShortsProfile::default();
        assert_eq!(ShortsProfile::from_json(&p.to_json()).unwrap(), p);
        let mut bad = p.clone();
        bad.platforms[0].ideal_min_ms = 1;
        assert!(ShortsProfile::from_json(&bad.to_json()).is_err());
    }

    fn source_info(duration_ms: i64) -> SourceInfo {
        SourceInfo {
            id: SourceId::new(HEX).unwrap(),
            duration: Ticks::from_millis(duration_ms),
            video: Some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio: true,
        }
    }

    #[test]
    fn no_cut_short_keeps_the_padded_range_whole() {
        let tr = long_transcript(2);
        let out = run(&tr, 2);
        let p = &out.proposals[0];
        let fps = Fps::new(30, 1).unwrap();
        let opts = ShortOptions {
            cut: None,
            captions: false,
            ..ShortOptions::default()
        };
        let plan = build_short(
            p,
            &tr,
            &source_info(tr.duration_ms as i64),
            fps,
            &opts,
            None,
        )
        .unwrap();
        assert_eq!(plan.cut_plan.kept.len(), 1);
        let k = plan.cut_plan.kept[0];
        assert!(k.start_ms() as u64 <= p.start_ms && k.end_ms() as u64 >= p.end_ms);
        assert!(!plan
            .actions
            .iter()
            .any(|a| matches!(a, rightkit_timeline::Action::AddTitle { .. })));
    }

    #[test]
    fn a_stale_proposal_is_refused() {
        let tr = long_transcript(2);
        let out = run(&tr, 1);
        let mut p = out.proposals[0].clone();
        p.start_ms += 10;
        let fps = Fps::new(30, 1).unwrap();
        let err = build_short(
            &p,
            &tr,
            &source_info(tr.duration_ms as i64),
            fps,
            &ShortOptions::default(),
            None,
        );
        assert!(matches!(err, Err(ShortsError::Mismatch(_))));
    }
}
