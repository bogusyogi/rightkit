//! Finds a confirmed spoken "zephyr stop" or "zephyr send" at the end of the finished transcript.
//! It combines the keyword spotter's wake time with the times the transcript already has for its words, so no model runs.
use super::control::ControlIntent;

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

/// Where the dictation ends, and how that was decided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommandStart {
    /// The start of the first word of the command.
    At {
        start_sec: f32,
        method: &'static str,
    },
    /// The transcript has no word from the command.
    NotTranscribed,
    /// The times do not say which words are the command.
    Unknown(&'static str),
}

struct Word {
    start: f32,
    letters: String,
}

fn words<'a>(tokens: impl IntoIterator<Item = (&'a str, f32)>) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    for (text, start) in tokens {
        if text.starts_with(char::is_whitespace) || words.is_empty() {
            words.push(Word {
                start,
                letters: String::new(),
            });
        }
        if let Some(word) = words.last_mut() {
            word.letters.extend(
                text.chars()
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

/// The first word of a confirmed command at the end of a transcript. `tokens` are the transcript's pieces with their
/// starts, a piece that opens a word leading with a space; `wake_sec` is the spotter's wake time on the same clock.
pub fn find_command_start<'a>(
    tokens: impl IntoIterator<Item = (&'a str, f32)>,
    intent: ControlIntent,
    wake_sec: f32,
) -> CommandStart {
    let command = match intent {
        ControlIntent::Stop => "zephyrstop",
        ControlIntent::Send => "zephyrsend",
        ControlIntent::Cancel => return CommandStart::Unknown("cancel"),
    };
    let words = words(tokens);
    if words.is_empty() || !wake_sec.is_finite() || words.iter().any(|word| !word.start.is_finite())
    {
        return CommandStart::Unknown("no_times");
    }
    let Some((first, method)) = first_command_word(&words, wake_sec, command) else {
        return CommandStart::NotTranscribed;
    };
    if method == "wake_time" && words.len() - first > WAKE_WORDS {
        return CommandStart::Unknown("too_many_words");
    }
    CommandStart::At {
        start_sec: words[first].start,
        method,
    }
}

#[cfg(test)]
#[path = "command_cut_tests.rs"]
mod tests;
