//! Cuts a confirmed spoken "zephyr stop" or "zephyr send" off the finished transcript.
//! It combines the keyword spotter's wake time with the times the transcript already has for its words, so no model runs.
use crate::control_cleanup::strip_explicit_control_tail;
use crate::trigger_audio_cut::drop_words_from_boundary;
use crate::{TimedToken, TranscriptionResult};
use rightkit_text_polish::text_pipeline::ControlIntent;

// Fitted on 123 recordings the owner ended by voice. The spotter reports its wake word this long after the word starts.
const WAKE_LAG_SEC: f32 = 0.26;
const FREE_ERROR_SEC: f32 = 0.25;
const COST_PER_SEC: f32 = 0.2;
const SEARCH_SEC: f32 = 1.2;
const SOUND_LIMIT: f32 = 0.5;
const SOUND_WORDS: usize = 6;
// When no ending sounds like the command, the wake time alone decides.
const WAKE_REACH_SEC: f32 = 0.45;
const WAKE_WORDS: usize = 5;

pub struct CommandCut {
    pub transcript: TranscriptionResult,
    pub method: &'static str,
    /// Start of the first word removed.
    pub boundary_sec: Option<f32>,
}

impl CommandCut {
    /// Whether nothing of the command is known to be left in the text.
    pub fn resolved(&self) -> bool {
        matches!(
            self.method,
            "text" | "sound_and_time" | "wake_time" | "not_transcribed"
        )
    }
}

struct Word {
    start: f32,
    letters: String,
}

fn words(tokens: &[TimedToken]) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    for token in tokens {
        if token.text.starts_with(char::is_whitespace) || words.is_empty() {
            words.push(Word {
                start: token.start,
                letters: String::new(),
            });
        }
        if let Some(word) = words.last_mut() {
            word.letters.extend(
                token
                    .text
                    .chars()
                    .flat_map(char::to_lowercase)
                    .filter(char::is_ascii_lowercase),
            );
        }
    }
    words
}

fn edits(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(x != y));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// The consonants of `letters`, those that recognition confuses sharing a class.
fn consonants(letters: &str) -> Vec<u8> {
    let mut classes: Vec<u8> = letters
        .replace("ph", "f")
        .bytes()
        .filter_map(|letter| match letter {
            b'b' | b'p' => Some(1),
            b'f' | b'v' | b'w' => Some(2),
            b'c' | b's' | b'z' | b'x' | b'j' | b'g' => Some(3),
            b'k' | b'q' => Some(4),
            b'd' | b't' => Some(5),
            b'm' | b'n' => Some(6),
            b'l' => Some(7),
            b'r' => Some(8),
            _ => None,
        })
        .collect();
    classes.dedup();
    classes
}

/// How unlike `heard` and `command` sound: 0 is the same, 1 is nothing in common.
fn unlikeness(heard: &str, command: &str) -> f32 {
    let share = |a: &[u8], b: &[u8]| edits(a, b) as f32 / a.len().max(b.len()).max(1) as f32;
    0.5 * share(heard.as_bytes(), command.as_bytes())
        + 0.5 * share(&consonants(heard), &consonants(command))
}

fn first_command_word(words: &[Word], wake: f32, command: &str) -> Option<(usize, &'static str)> {
    let mut best: Option<(f32, usize)> = None;
    for first in words.len().saturating_sub(SOUND_WORDS)..words.len() {
        let offset = words[first].start - wake;
        if offset.abs() > SEARCH_SEC {
            continue;
        }
        let heard: String = words[first..]
            .iter()
            .map(|word| word.letters.as_str())
            .collect();
        let late = ((offset + WAKE_LAG_SEC).abs() - FREE_ERROR_SEC).max(0.0);
        let cost = unlikeness(&heard, command) + COST_PER_SEC * late;
        if best.is_none_or(|(lowest, _)| cost < lowest) {
            best = Some((cost, first));
        }
    }
    if let Some((_, first)) = best.filter(|(cost, _)| *cost <= SOUND_LIMIT) {
        return Some((first, "sound_and_time"));
    }
    let first = words
        .iter()
        .rposition(|word| word.start < wake - WAKE_REACH_SEC)
        .map_or(0, |before| before + 1);
    (first < words.len()).then_some((first, "wake_time"))
}

/// `wake_sample` is the spotter's wake time in the 16 kHz recording that `full` transcribes.
pub fn cut_confirmed_command(
    mut full: TranscriptionResult,
    intent: ControlIntent,
    wake_sample: usize,
) -> CommandCut {
    let unchanged = |transcript, method| CommandCut {
        transcript,
        method,
        boundary_sec: None,
    };
    if let Some(text) = strip_explicit_control_tail(&full.text, intent) {
        full.text = text;
        full.tokens.clear();
        return unchanged(full, "text");
    }
    let command = match intent {
        ControlIntent::Stop => "zephyrstop",
        ControlIntent::Send => "zephyrsend",
        ControlIntent::Cancel => return unchanged(full, "cancel"),
    };
    if wake_sample == 0 || full.tokens.is_empty() {
        return unchanged(full, "no_times");
    }
    if full
        .tokens
        .iter()
        .any(|token| !token.start.is_finite() || !token.end.is_finite())
    {
        return unchanged(full, "bad_times");
    }
    let words = words(&full.tokens);
    let Some((first, method)) = first_command_word(&words, wake_sample as f32 / 16_000.0, command)
    else {
        return unchanged(full, "not_transcribed");
    };
    if method == "wake_time" && words.len() - first > WAKE_WORDS {
        return unchanged(full, "too_many_words");
    }
    let boundary = words[first].start;
    let Some((text, tokens)) = drop_words_from_boundary(&full.text, &full.tokens, boundary) else {
        return unchanged(full, "text_and_times_differ");
    };
    CommandCut {
        transcript: TranscriptionResult { text, tokens },
        method,
        boundary_sec: Some(boundary),
    }
}

#[cfg(test)]
#[path = "command_cut_tests.rs"]
mod tests;
