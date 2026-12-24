//! Moving a proposal's edges to the bounds a person trimmed it to, on word edges.

use rightkit_transcript::Transcript;

use crate::error::ShortsError;
use crate::propose::Proposal;

impl Proposal {
    /// Moves the proposal to the words nearest the asked bounds (source ms); a missing bound
    /// keeps the current one, and with neither nothing changes. The clip range is cut at the
    /// word edges, without the silence padding a proposed range carries.
    pub fn trim(
        &mut self,
        transcript: &Transcript,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
    ) -> Result<(), ShortsError> {
        if start_ms.is_none() && end_ms.is_none() {
            return Ok(());
        }
        let want_start = start_ms.unwrap_or(self.start_ms);
        let want_end = end_ms.unwrap_or(self.end_ms);
        let words = &transcript.words;
        let invalid = |why: &str| ShortsError::Invalid(why.into());
        let first = words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.end_ms > want_start)
            .min_by_key(|(_, w)| w.start_ms.abs_diff(want_start))
            .map(|(i, _)| i)
            .ok_or_else(|| invalid("start_ms is past the last word of the transcript"))?;
        let last = words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.start_ms < want_end)
            .min_by_key(|(_, w)| w.end_ms.abs_diff(want_end))
            .map(|(i, _)| i)
            .ok_or_else(|| invalid("end_ms is before the first word of the transcript"))?;
        if last < first {
            return Err(invalid("trimmed range contains no words"));
        }
        self.first_word = first;
        self.last_word = last;
        self.start_ms = words[first].start_ms;
        self.end_ms = words[last].end_ms;
        self.duration_ms = self.end_ms - self.start_ms;
        self.clip_start_ms = self.start_ms;
        self.clip_end_ms = self.end_ms;
        self.transcript = words[first..=last]
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{propose_shorts, Proposal, ProposeInput, ShortsProfile};
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };

    /// One long sentence, a word every 500 ms, each 450 ms long.
    fn fixture() -> (Transcript, Proposal) {
        let words: Vec<Word> = "Here is the first complete thought about the garden, and it runs for a good while before the whole story finally comes to a proper end today."
            .split_whitespace()
            .cycle()
            .take(56)
            .enumerate()
            .map(|(i, text)| Word {
                text: text.into(),
                start_ms: i as u64 * 500,
                end_ms: i as u64 * 500 + 450,
                confidence: Some(0.9),
                end_source: EndSource::Model,
            })
            .collect();
        let duration_ms = words.len() as u64 * 500;
        let transcript = Transcript {
            schema: SCHEMA.into(),
            source_blake3: "ab".repeat(32),
            language: "en".into(),
            duration_ms,
            vad: vec![Span {
                start_ms: 0,
                end_ms: duration_ms,
            }],
            words,
            model: ModelRef {
                id: "synthetic".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        };
        let proposal = propose_shorts(
            &ProposeInput::new(&transcript),
            &ShortsProfile::default(),
            1,
        )
        .unwrap()
        .proposals
        .remove(0);
        (transcript, proposal)
    }

    #[test]
    fn trimmed_bounds_land_on_word_edges_without_padding() {
        let (tr, mut p) = fixture();
        p.trim(&tr, Some(1_020), Some(9_900)).unwrap();
        assert_eq!((p.first_word, p.last_word), (2, 19));
        assert_eq!((p.start_ms, p.end_ms, p.duration_ms), (1_000, 9_950, 8_950));
        assert_eq!((p.clip_start_ms, p.clip_end_ms), (1_000, 9_950));
        assert!(p.transcript.starts_with(&tr.words[2].text));
    }

    #[test]
    fn no_bounds_change_nothing_and_an_empty_range_is_refused() {
        let (tr, p) = fixture();
        let mut same = p.clone();
        same.trim(&tr, None, None).unwrap();
        assert_eq!(same, p);
        assert!(p.clone().trim(&tr, Some(60_000), None).is_err());
        assert!(p.clone().trim(&tr, Some(5_000), Some(1_000)).is_err());
    }
}
