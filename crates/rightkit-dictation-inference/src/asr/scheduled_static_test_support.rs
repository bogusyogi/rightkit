//! Drivers and accessors the scheduler tests use on [`ScheduledStatic15`].

use super::{scheduled_static15_ready_segment, ScheduledStatic15};
use rightkit_asr::parakeet_core::{TimedToken, TranscriptionResult};

impl ScheduledStatic15 {
    /// Tokens committed so far, in recording-absolute time. Excludes the
    /// final tail — combine with `finish`'s returned tail tokens for the
    /// complete recording.
    pub(crate) fn committed_tokens(&self) -> &[TimedToken] {
        &self.committed_tokens
    }

    pub(crate) fn tail_samples(&self, total_samples: usize) -> usize {
        total_samples.saturating_sub(self.committed_samples)
    }

    /// Decode every complete 15-second window that capture has made ready.
    /// The cut and seam policy are exactly the locked deferred static-15 policy.
    pub(crate) fn process_ready<F>(
        &mut self,
        samples: &[f32],
        mut decode: F,
    ) -> Result<usize, String>
    where
        F: FnMut(&[f32]) -> Result<String, String>,
    {
        let mut committed_now = 0;
        while let Some(segment) = scheduled_static15_ready_segment(samples, self.committed_samples)
        {
            let text = decode(&samples[segment.clone()])?;
            self.commit_window(segment.start, segment.end, &text, Vec::new())?;
            committed_now += 1;
        }
        Ok(committed_now)
    }

    pub(crate) fn finish<F>(&mut self, samples: &[f32], decode: F) -> Result<String, String>
    where
        F: FnMut(&[f32]) -> Result<TranscriptionResult, String>,
    {
        self.finish_result(samples, decode)
            .map(|result| result.text)
    }
}
