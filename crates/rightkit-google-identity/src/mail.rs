//! Mail discovery, message fetch and calendar reads for the saved account, under deadlines that
//! allow for the Gmail quota wait.

use std::time::Duration;

use rightkit_google_apis::discovery::{self, Discovery, Fault, RawEvent, RawMail};

use crate::{Failure, Home};

// A message fetch can wait out one Gmail quota minute before its request starts.
const QUOTA_WAIT_SECS: u64 = 60;
const DISCOVER_DEADLINE: Duration = Duration::from_secs(90 + QUOTA_WAIT_SECS);
const FETCH_DEADLINE: Duration = Duration::from_secs(45 + QUOTA_WAIT_SECS);
const CALENDAR_DEADLINE: Duration = Duration::from_secs(60);

impl Home {
    /// A mail or calendar fault as a [`Failure`].
    pub fn mail_failure(&self, fault: Fault) -> Failure {
        match fault {
            Fault::Google(error) => self.from_google(&error),
            Fault::NotFound => Failure::new("google_not_found", "Gmail no longer has that message"),
            Fault::BadTime => Failure::new("google_bad_time", "a time could not be written"),
        }
    }

    /// The messages of `label` since `cursor`, or the newest when it is absent or too old.
    pub fn discover_mail(
        &self,
        cursor: Option<&str>,
        label: &str,
        not_before_ms: i64,
        reconcile_max: usize,
    ) -> Result<Discovery, Failure> {
        let g = self.client()?;
        let cursor = cursor.map(str::to_string);
        let label = label.to_string();
        self.run(DISCOVER_DEADLINE, async move {
            discovery::discover(g, cursor, label, not_before_ms, reconcile_max)
                .await
                .map_err(|fault| self.mail_failure(fault))
        })
    }

    /// One message by id.
    pub fn fetch_mail(&self, id: &str) -> Result<RawMail, Failure> {
        let g = self.client()?;
        let id = id.to_string();
        self.run(FETCH_DEADLINE, async move {
            discovery::fetch(g, id)
                .await
                .map_err(|fault| self.mail_failure(fault))
        })
    }

    /// Events of one calendar between two times in Unix seconds.
    pub fn calendar_events(
        &self,
        calendar_id: &str,
        from_secs: i64,
        to_secs: i64,
        limit: usize,
    ) -> Result<Vec<RawEvent>, Failure> {
        let (min, max) =
            discovery::window(from_secs, to_secs).map_err(|fault| self.mail_failure(fault))?;
        let g = self.client()?;
        let calendar_id = calendar_id.to_string();
        self.run(CALENDAR_DEADLINE, async move {
            discovery::events(g, calendar_id, min, max, limit)
                .await
                .map_err(|fault| self.mail_failure(fault))
        })
    }
}
