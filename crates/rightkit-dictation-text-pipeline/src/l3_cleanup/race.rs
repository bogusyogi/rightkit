//! Dictation polish asks a second model when the first is slow, and takes the first answer that passes.
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use super::transport::ProviderFailure;

/// How long the backup may still answer after it was asked.
const BACKUP_TIME: Duration = Duration::from_secs(2);

/// How long the first model has alone. Most answers for the length are in by then.
pub(crate) fn head_start(input: &str) -> Duration {
    let chars = input.chars().count() as u64;
    Duration::from_micros(800_000 + chars.saturating_mul(350)).min(Duration::from_millis(2_500))
}

/// The longest a dictation waits for polish.
pub(crate) fn longest_wait(head_start: Duration) -> Duration {
    head_start + BACKUP_TIME
}

pub(crate) struct Answer {
    pub(crate) model: usize,
    pub(crate) result: Result<String, ProviderFailure>,
    pub(crate) took: Duration,
}

/// Ask model 0, then model 1 after `head_start` or as soon as model 0 fails. `ask` must return at once and send one
/// [`Answer`]. `accept` judges each answer; the first it accepts is returned and a later one is dropped.
pub(crate) fn first_accepted(
    head_start: Duration,
    mut ask: impl FnMut(usize, Duration, Sender<Answer>),
    mut accept: impl FnMut(Answer) -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    let started = Instant::now();
    let limit = longest_wait(head_start);
    let (send, answers) = channel();
    ask(0, limit, send.clone());
    let (mut asked, mut answered, mut last_error) = (1, 0, "timeout");
    loop {
        let until = if asked == 1 { head_start } else { limit };
        match answers.recv_timeout(until.saturating_sub(started.elapsed())) {
            Ok(answer) => {
                answered += 1;
                match accept(answer) {
                    Ok(text) => return Ok(text),
                    Err(error) => last_error = error,
                }
                if asked == 2 && answered == 2 {
                    return Err(last_error);
                }
            }
            Err(RecvTimeoutError::Timeout) if asked == 1 => {}
            Err(_) => return Err(last_error),
        }
        if asked == 1 {
            ask(1, limit.saturating_sub(started.elapsed()), send.clone());
            asked = 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD_START: Duration = Duration::from_millis(60);

    /// Runs the race with models that answer `text` after a delay in ms; `None` never answers. Text "bad" is refused.
    fn race(
        models: [(u64, Option<&'static str>); 2],
    ) -> (Result<String, &'static str>, usize, u128) {
        let (began, mut asked) = (Instant::now(), 0);
        let result = first_accepted(
            HEAD_START,
            |model, budget, send| {
                asked += 1;
                let (delay, text) = models[model];
                assert!(budget <= longest_wait(HEAD_START));
                if let Some(text) = text {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(delay));
                        let _ = send.send(Answer {
                            model,
                            result: Ok(text.to_string()),
                            took: Duration::from_millis(delay),
                        });
                    });
                }
            },
            |answer| match answer.result {
                Ok(text) if text != "bad" => Ok(text),
                _ => Err("rejected_output"),
            },
        );
        (result, asked, began.elapsed().as_millis())
    }

    #[test]
    fn a_quick_first_answer_asks_nobody_else() {
        let (result, asked, _) = race([(1, Some("first")), (0, Some("second"))]);
        assert_eq!((result, asked), (Ok("first".into()), 1));
    }

    #[test]
    fn a_silent_first_model_costs_the_head_start_and_not_its_whole_limit() {
        let (result, asked, took) = race([(0, None), (20, Some("second"))]);
        assert_eq!((result, asked), (Ok("second".into()), 2));
        assert!(took < 1_000, "{took} ms");
    }

    #[test]
    fn a_refused_backup_leaves_the_slow_first_answer_in_play() {
        let (result, _, _) = race([(250, Some("first")), (1, Some("bad"))]);
        assert_eq!(result, Ok("first".into()));
    }

    #[test]
    fn a_refused_first_answer_asks_the_backup_at_once() {
        let (result, asked, took) = race([(1, Some("bad")), (1, Some("second"))]);
        assert_eq!((result, asked), (Ok("second".into()), 2));
        assert!(took < 1_000, "{took} ms");
    }

    #[test]
    fn two_refused_answers_end_the_wait() {
        let (result, _, took) = race([(1, Some("bad")), (1, Some("bad"))]);
        assert_eq!(result, Err("rejected_output"));
        assert!(took < 1_000, "{took} ms");
    }

    #[test]
    fn a_long_dictation_never_waits_five_seconds() {
        let long = "word ".repeat(400);
        assert_eq!(head_start(&long), Duration::from_millis(1_500));
        assert_eq!(
            longest_wait(head_start(&long)),
            Duration::from_millis(3_500)
        );
        assert!(longest_wait(head_start(&"word ".repeat(4_000))) < Duration::from_secs(5));
    }
}
