//! LLM-first ranking with a heuristic fallback.
//!
//! [`propose_shorts_ranked`] sends transcript sentences (ids, no times) to a
//! [`MomentProvider`], validates every returned moment against recogniser word
//! boundaries, runs the validated windows through the same heuristic stage scorer as
//! the fallback, and blends the model score into the composite. Without a provider (no
//! key) or when the provider fails or returns nothing usable, the 9-stage heuristic
//! pipeline runs and `ranking.fallback_reason` says why.

use std::collections::BTreeMap;

use crate::budget::{plan_requests, BudgetAction};
use crate::config::{PlatformWindow, ShortsProfile};
use crate::error::ShortsError;
use crate::llm::{
    fixed_prompt_chars, sentence_chars, LlmMoment, MomentProvider, MomentRequest, SentenceItem,
};
use crate::propose::*;
use crate::score::norm_word;

/// The request for `sentences` under the profile's limits (no sentences: the shell whose
/// fixed prompt size the budget measures).
fn request_for(
    sentences: Vec<SentenceItem>,
    profile: &ShortsProfile,
    primary: &PlatformWindow,
) -> MomentRequest {
    MomentRequest {
        sentences,
        max_moments: profile.llm.max_moments_per_request,
        min_duration_ms: primary.min_duration_ms,
        ideal_min_ms: primary.ideal_min_ms,
        ideal_max_ms: primary.ideal_max_ms,
        max_duration_ms: primary.max_duration_ms,
    }
}

const MAX_REPORTED_LLM_REJECTIONS: usize = 50;

fn tokens(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(norm_word)
        .filter(|t| !t.is_empty())
        .collect()
}

/// `needle` appears as a contiguous run of tokens inside `hay`.
fn contains_run(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty()
        && needle.len() <= hay.len()
        && hay.windows(needle.len()).any(|w| w == needle)
}

fn clean_title(text: &str, max: usize) -> String {
    let question = text.trim_end().ends_with('?');
    let t = text
        .trim()
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '\u{2026}'])
        .trim();
    let reserve = usize::from(question);
    let mut out = String::new();
    for w in t.split_whitespace() {
        let next = if out.is_empty() {
            w.to_string()
        } else {
            format!("{out} {w}")
        };
        if next.chars().count() + reserve > max {
            break;
        }
        out = next;
    }
    let mut chars = out.chars();
    let mut title = match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => return String::new(),
    };
    if question {
        title.push('?');
    }
    title
}

/// Ranks with the LLM when `provider` is `Ok`, else (or on any failure) with the
/// heuristic scorer. `Err(reason)` is why no provider is available.
pub fn propose_shorts_ranked(
    input: &ProposeInput<'_>,
    profile: &ShortsProfile,
    count: usize,
    provider: Result<&dyn MomentProvider, String>,
) -> Result<Proposals, ShortsError> {
    profile.validate()?;
    input.transcript.validate()?;
    if let Some(features) = input.audio {
        features.validate()?;
    }
    let provider = match provider {
        Ok(p) => p,
        Err(reason) => {
            return propose_heuristic(input, profile, count, RankingInfo::heuristic(Some(reason)))
        }
    };
    let tr = input.transcript;
    let words = &tr.words;
    let primary = profile.primary();
    let cx = Ctx {
        input,
        profile,
        sents: sentences(words, profile),
    };

    // Sentence list for the model: filler-only sentences are left out, ids are global.
    let items: Vec<(usize, SentenceItem)> = cx
        .sents
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let (f, l) = trimmed_range(*s, words, profile)?;
            let text = words[f..=l]
                .iter()
                .map(|w| w.text.trim())
                .collect::<Vec<_>>()
                .join(" ");
            Some((
                i,
                SentenceItem {
                    id: format!("s{:04}", i + 1),
                    start_ms: words[f].start_ms,
                    end_ms: words[l].end_ms,
                    text,
                },
            ))
        })
        .collect();

    let mut info = RankingInfo {
        method: "llm".into(),
        provider: Some(provider.name().to_string()),
        model: Some(provider.model().to_string()),
        fallback_reason: None,
        llm_moments_returned: 0,
        llm_moments_accepted: 0,
        llm_rejections: Vec::new(),
        prompt_budget: None,
    };
    let fallback = |mut info: RankingInfo, reason: String| {
        info.method = "heuristic".into();
        info.fallback_reason = Some(reason);
        propose_heuristic(input, profile, count, info)
    };

    // Token budget: pack sentences into requests that fit the prompt budget.
    let shell = request_for(Vec::new(), profile, primary);
    let line_chars: Vec<usize> = items.iter().map(|(_, it)| sentence_chars(it)).collect();
    let plan = plan_requests(
        &line_chars,
        fixed_prompt_chars(&shell),
        profile.llm.prompt_token_budget,
        profile.llm.max_sentences_per_request,
    );
    info.prompt_budget = Some(plan.report.clone());
    if plan.report.action == BudgetAction::Refused {
        let reason = format!(
            "prompt token budget refused the LLM request: {}",
            plan.report.note
        );
        return fallback(info, reason);
    }

    let id_to_sentence: BTreeMap<&str, usize> =
        items.iter().map(|(i, it)| (it.id.as_str(), *i)).collect();
    let mut by_window: BTreeMap<(usize, usize), Proposal> = BTreeMap::new();
    let mut rejected: Vec<RejectedWindow> = Vec::new();
    for range in &plan.requests {
        let part = &items[range.clone()];
        let request = request_for(
            part.iter().map(|(_, it)| it.clone()).collect(),
            profile,
            primary,
        );
        let moments = match provider.rank_moments(&request) {
            Ok(m) => m,
            Err(e) => {
                return fallback(info, format!("provider error: {e}"));
            }
        };
        let allowed: BTreeMap<&str, usize> = part
            .iter()
            .filter_map(|(i, it)| {
                id_to_sentence
                    .get(it.id.as_str())
                    .map(|_| (it.id.as_str(), *i))
            })
            .collect();
        for m in moments.iter().take(profile.llm.max_moments_per_request) {
            info.llm_moments_returned += 1;
            match validate_moment(&cx, m, &allowed, provider) {
                Ok(p) => {
                    info.llm_moments_accepted += 1;
                    let key = (p.first_word, p.last_word);
                    match by_window.get(&key) {
                        Some(old) if old.scores.composite >= p.scores.composite => {}
                        _ => {
                            by_window.insert(key, p);
                        }
                    }
                }
                Err(r) => {
                    if info.llm_rejections.len() < MAX_REPORTED_LLM_REJECTIONS {
                        info.llm_rejections.push(format!(
                            "{}..{}: {} ({})",
                            m.start_sentence, m.end_sentence, r.reason, r.stage
                        ));
                    }
                    if rejected.len() < profile.max_reported_rejections {
                        rejected.push(r);
                    }
                }
            }
        }
    }
    if by_window.is_empty() {
        let reason = format!(
            "the model returned no usable moments ({} returned, all rejected by word-boundary \
             or stage validation)",
            info.llm_moments_returned
        );
        return fallback(info, reason);
    }
    let windows_considered = info.llm_moments_returned;
    let rejected_total = info.llm_moments_returned - info.llm_moments_accepted;
    let (proposals, suppressed_overlap) = finish(by_window.into_values().collect(), profile, count);
    Ok(Proposals {
        schema: PROPOSALS_SCHEMA.into(),
        status: "proposed".into(),
        selected_id: None,
        profile_version: profile.profile_version,
        platform: profile.primary_platform.clone(),
        source_blake3: tr.source_blake3.clone(),
        windows_considered,
        windows_truncated: false,
        suppressed_overlap,
        rejected_total,
        rejected,
        ranking: info,
        proposals,
    })
}

/// Resolves a moment's sentence ids to word edges and runs the heuristic gates and
/// stage scores on that window; merges the model score into the composite.
fn validate_moment(
    cx: &Ctx<'_>,
    m: &LlmMoment,
    allowed: &BTreeMap<&str, usize>,
    provider: &dyn MomentProvider,
) -> Result<Proposal, RejectedWindow> {
    let (profile, tr) = (cx.profile, cx.input.transcript);
    let words = &tr.words;
    let bad = |reason: String| RejectedWindow {
        start_ms: 0,
        end_ms: 0,
        stage: "llm_validation".into(),
        reason,
    };
    let lookup = |id: &str| {
        allowed
            .get(id)
            .copied()
            .ok_or_else(|| bad(format!("unknown sentence id {id:?}")))
    };
    let (si, sj) = (lookup(&m.start_sentence)?, lookup(&m.end_sentence)?);
    if si > sj {
        return Err(bad("end_sentence precedes start_sentence".into()));
    }
    if !m.score.is_finite() || !(0.0..=1.0).contains(&m.score) {
        return Err(bad(format!("score {} outside 0..=1", m.score)));
    }
    let (first, _) = trimmed_range(cx.sents[si], words, profile)
        .ok_or_else(|| bad("start sentence is only fillers".into()))?;
    let (_, last) = trimmed_range(cx.sents[sj], words, profile)
        .ok_or_else(|| bad("end sentence is only fillers".into()))?;
    if last >= words.len() || first > last || words[last].end_ms > tr.duration_ms {
        return Err(bad("moment is outside the transcript".into()));
    }
    for k in first..last {
        let pause = words[k + 1].start_ms.saturating_sub(words[k].end_ms) as i64;
        if pause > profile.windows.max_internal_pause_ms {
            return Err(bad(format!("moment spans a {pause}ms pause")));
        }
    }
    let mut p = score_window(cx, si, sj, first, last)?;

    let hook_tokens = tokens(&m.hook_text);
    let verified = contains_run(&tokens(&p.transcript), &hook_tokens);
    if verified {
        let title = clean_title(&m.hook_text, profile.title.max_chars);
        if !title.is_empty() {
            p.title = title;
        }
    }
    let heuristic = p.scores.composite;
    let blend = profile.llm.blend;
    p.scores.composite = (1.0 - blend) * heuristic + blend * m.score;
    p.rationale = format!(
        "{} | model score {:.2} blended at {:.2} -> {:.2}",
        p.rationale, m.score, blend, p.scores.composite
    );
    p.llm = Some(LlmEvidence {
        provider: provider.name().to_string(),
        model: provider.model().to_string(),
        score: m.score,
        reason: m.reason.clone(),
        hook_text: m.hook_text.clone(),
        hook_verified: verified,
        start_sentence: m.start_sentence.clone(),
        end_sentence: m.end_sentence.clone(),
        heuristic_composite: heuristic,
    });
    Ok(p)
}

#[cfg(test)]
mod tests {
    // The typed judge verdict, the LLM prompt token budget, and measured audio inputs to
    // ranking. A mocked provider and a synthetic transcript: no network, no model.

    use std::cell::RefCell;

    use crate::llm::*;
    use crate::*;
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };
    use serde_json::json;

    const HEX: &str = "efefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefef";

    /// Nine sentences (ids s0001..s0009), eight seconds each, 0.6 s apart.
    fn talk() -> Transcript {
        let texts = [
            "Here is how we plan the whole week ahead.",
            "Did you know that nobody tells you the biggest mistake?",
            "Most people skip the review and it costs them dearly.",
            "The truth is tested results show forty percent gains.",
            "That is why a simple routine wins in the end.",
            "Next we move on to the boring budget details.",
            "Honestly the spreadsheet needs a lot of careful attention.",
            "Never stop asking what if the plan could be better.",
            "Thanks for watching and see you next time everyone.",
        ];
        let mut words = Vec::new();
        let mut t = 1_000u64;
        for text in texts {
            let ws: Vec<&str> = text.split_whitespace().collect();
            let per = 8_000 / ws.len() as u64;
            for w in ws {
                words.push(Word {
                    text: w.into(),
                    start_ms: t,
                    end_ms: t + per - 60,
                    confidence: Some(0.95),
                    end_source: EndSource::Model,
                });
                t += per;
            }
            t += 600;
        }
        let vad = words
            .iter()
            .map(|w| Span {
                start_ms: w.start_ms,
                end_ms: w.end_ms,
            })
            .collect();
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: HEX.into(),
            language: "en".into(),
            duration_ms: t + 1_000,
            words,
            vad,
            model: ModelRef {
                id: "m".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        }
    }

    struct Mock {
        moments: Vec<LlmMoment>,
        seen: RefCell<Vec<MomentRequest>>,
    }

    impl Mock {
        fn ok(moments: Vec<LlmMoment>) -> Self {
            Self {
                moments,
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl MomentProvider for Mock {
        fn name(&self) -> &str {
            "mock"
        }
        fn model(&self) -> &str {
            "mock-1"
        }
        fn rank_moments(&self, r: &MomentRequest) -> Result<Vec<LlmMoment>, ProviderError> {
            self.seen.borrow_mut().push(r.clone());
            Ok(self.moments.clone())
        }
    }

    fn moment(a: &str, b: &str, hook: &str, score: f64) -> LlmMoment {
        LlmMoment {
            start_sentence: a.into(),
            end_sentence: b.into(),
            hook_text: hook.into(),
            reason: "because".into(),
            score,
        }
    }

    // --- typed judge verdict

    #[test]
    fn judge_verdict_parses_into_typed_moments() {
        let verdict = JudgeVerdict::from_tool_input(&json!({"moments": [
            {"start_sentence": "s0002", "end_sentence": "s0003", "hook_text": "Did you know",
             "reason": "a question that opens the clip", "score": 0.7}
        ]}))
        .expect("a well-formed verdict parses");
        assert_eq!(verdict.moments.len(), 1);
        assert_eq!(verdict.moments[0].start_sentence, "s0002");
        assert_eq!(verdict.moments[0].hook_text, "Did you know");
        assert_eq!(verdict.moments[0].score, 0.7);
    }

    #[test]
    fn judge_verdict_rejects_blank_fields_out_of_range_scores_and_extra_keys() {
        for bad in [
            json!({"moments": [{"start_sentence": " ", "end_sentence": "s0002",
                   "hook_text": "h", "reason": "r", "score": 0.5}]}),
            json!({"moments": [{"start_sentence": "s0001", "end_sentence": "s0002",
                   "hook_text": "   ", "reason": "r", "score": 0.5}]}),
            json!({"moments": [{"start_sentence": "s0001", "end_sentence": "s0002",
                   "hook_text": "h", "reason": "r", "score": 1.5}]}),
            json!({"moments": [], "notes": "not in the schema"}),
        ] {
            assert!(
                matches!(
                    JudgeVerdict::from_tool_input(&bad),
                    Err(ProviderError::Malformed(_))
                ),
                "{bad}"
            );
        }
    }

    // --- prompt token budget

    #[test]
    fn budget_plan_truncates_requests_and_still_sends_every_sentence() {
        // 40 characters is 10 tokens; a 25-token budget fits two lines (20 tokens), not three.
        let plan = plan_requests(&[40; 9], 0, 25, 10);
        assert_eq!(plan.requests, vec![0..2, 2..4, 4..6, 6..8, 8..9]);
        assert_eq!(plan.report.action, BudgetAction::Truncated);
        assert_eq!(plan.report.requests_cut_by_budget, 4);
        assert_eq!(plan.report.sentences_sent, 9);
        assert_eq!(plan.report.max_request_tokens, 20);
        assert!(plan.report.refused_sentences.is_empty());
    }

    #[test]
    fn budget_plan_refuses_a_sentence_too_large_alone_and_names_it() {
        let plan = plan_requests(&[40, 400, 40], 0, 25, 10);
        assert_eq!(plan.report.refused_sentences, vec![1]);
        assert_eq!(plan.requests, vec![0..1, 2..3]);
        assert_eq!(plan.report.action, BudgetAction::Truncated);
        assert_eq!(plan.report.sentences_sent, 2);
    }

    #[test]
    fn budget_plan_sends_nothing_when_the_fixed_prompt_alone_is_over_budget() {
        // 200 characters is 50 tokens, over a 25-token budget before any sentence is added.
        let plan = plan_requests(&[40, 40], 200, 25, 10);
        assert_eq!(plan.report.action, BudgetAction::Refused);
        assert!(plan.requests.is_empty());
        assert_eq!(plan.report.sentences_sent, 0);
        assert!(plan.report.note.contains("over the 25-token budget"));
    }

    #[test]
    fn a_budget_too_small_for_the_prompt_sends_nothing_and_falls_back_with_the_report() {
        let tr = talk();
        let mut profile = ShortsProfile::default();
        profile.llm.prompt_token_budget = 1;
        let mock = Mock::ok(vec![moment("s0001", "s0002", "Did you know", 0.9)]);
        let p = propose_shorts_ranked(&ProposeInput::new(&tr), &profile, 3, Ok(&mock)).unwrap();
        assert!(mock.seen.borrow().is_empty(), "no request may be sent");
        assert_eq!(p.ranking.method, "heuristic");
        let reason = p.ranking.fallback_reason.as_deref().unwrap_or("");
        assert!(reason.contains("token budget"), "{reason}");
        let report = p.ranking.prompt_budget.expect("the refusal is reported");
        assert_eq!(report.action, BudgetAction::Refused);
    }

    // --- measured audio

    #[test]
    fn audio_features_validate_their_measured_values() {
        let bad_lufs = AudioFeatures {
            loudness: vec![LoudnessSample {
                source_ms: 0,
                lufs: 5.0,
            }],
            laughter: vec![],
        };
        assert!(bad_lufs.validate().is_err());
        let backwards = AudioFeatures {
            loudness: vec![],
            laughter: vec![LaughterSpan {
                start_ms: 900,
                end_ms: 800,
                confidence: 0.5,
            }],
        };
        assert!(backwards.validate().is_err());
        let bad_confidence = AudioFeatures {
            loudness: vec![],
            laughter: vec![LaughterSpan {
                start_ms: 0,
                end_ms: 100,
                confidence: 1.5,
            }],
        };
        assert!(bad_confidence.validate().is_err());
        assert!(AudioFeatures::default().validate().is_ok());
    }

    #[test]
    fn window_audio_takes_mean_loudness_and_confidence_weighted_laughter() {
        let feats = AudioFeatures {
            loudness: vec![
                LoudnessSample {
                    source_ms: 1_000,
                    lufs: -14.0,
                },
                LoudnessSample {
                    source_ms: 2_000,
                    lufs: -16.0,
                },
                LoudnessSample {
                    source_ms: 9_000,
                    lufs: -30.0,
                },
            ],
            laughter: vec![
                LaughterSpan {
                    start_ms: 4_000,
                    end_ms: 5_000,
                    confidence: 1.0,
                },
                LaughterSpan {
                    start_ms: 5_000,
                    end_ms: 6_000,
                    confidence: 0.5,
                },
            ],
        };
        let a = window_audio(&feats, 1_000, 3_000);
        assert_eq!(a.loudness_samples, 2);
        assert!((a.mean_lufs.unwrap() + 15.0).abs() < 1e-9);
        assert_eq!(a.laughter_score, 0.0);

        // 1000 ms at confidence 1.0 plus 1000 ms at 0.5, over a 4000 ms window.
        let b = window_audio(&feats, 3_000, 7_000);
        assert_eq!(b.loudness_samples, 0);
        assert!(b.mean_lufs.is_none());
        assert!((b.laughter_score - 0.375).abs() < 1e-9);
    }

    #[test]
    fn audio_adjustment_is_signed_bounded_and_explained() {
        let rules = AudioRules::default(); // max 0.05, laughter weight 0.5, -16 LUFS +/- 6 LU
        let up = audio_adjustment(
            &WindowAudio {
                loudness_samples: 2,
                mean_lufs: Some(-16.0),
                laughter_score: 1.0,
            },
            &rules,
        );
        assert!((up.delta - 0.025).abs() < 1e-9, "{}", up.delta);
        assert!(up.rationale.contains("measured audio"));

        // 24 LU from target is 18 LU past the tolerance: full penalty, term -1.
        let down = audio_adjustment(
            &WindowAudio {
                loudness_samples: 3,
                mean_lufs: Some(-40.0),
                laughter_score: 0.0,
            },
            &rules,
        );
        assert!((down.delta + 0.05).abs() < 1e-9, "{}", down.delta);

        let none = audio_adjustment(
            &WindowAudio {
                loudness_samples: 0,
                mean_lufs: None,
                laughter_score: 0.0,
            },
            &rules,
        );
        assert_eq!(none.delta, 0.0);
        assert!(none.rationale.contains("no measured audio"));

        let disabled = AudioRules {
            max_adjustment: 0.0,
            ..rules
        };
        assert_eq!(
            audio_adjustment(
                &WindowAudio {
                    loudness_samples: 2,
                    mean_lufs: Some(-16.0),
                    laughter_score: 1.0,
                },
                &disabled
            )
            .delta,
            0.0
        );
    }

    #[test]
    fn measured_laughter_raises_windows_only_when_supplied_and_says_so() {
        let tr = talk();
        let profile = ShortsProfile::default();
        let base = propose_shorts(&ProposeInput::new(&tr), &profile, 50).unwrap();

        // Laughter across the whole transcript: every window earns the same bounded bonus.
        let feats = AudioFeatures {
            loudness: vec![],
            laughter: vec![LaughterSpan {
                start_ms: 0,
                end_ms: tr.duration_ms,
                confidence: 1.0,
            }],
        };
        let mut input = ProposeInput::new(&tr);
        input.audio = Some(&feats);
        let boosted = propose_shorts(&input, &profile, 50).unwrap();

        assert!(!boosted.proposals.is_empty());
        let mut matched = 0;
        for p in &boosted.proposals {
            assert!(p.rationale.contains("measured audio"), "{}", p.rationale);
            if let Some(b) = base.proposals.iter().find(|b| b.id == p.id) {
                matched += 1;
                assert!(p.scores.composite > b.scores.composite, "{}", p.id);
            }
        }
        assert!(matched > 0, "some windows must appear in both runs");
        assert!(base
            .proposals
            .iter()
            .all(|b| !b.rationale.contains("measured audio")));
    }

    #[test]
    fn invalid_measured_audio_is_refused_before_ranking() {
        let tr = talk();
        let profile = ShortsProfile::default();
        let bad = AudioFeatures {
            loudness: vec![LoudnessSample {
                source_ms: 0,
                lufs: f64::NAN,
            }],
            laughter: vec![],
        };
        let mut input = ProposeInput::new(&tr);
        input.audio = Some(&bad);
        assert!(propose_shorts(&input, &profile, 3).is_err());
    }
}
