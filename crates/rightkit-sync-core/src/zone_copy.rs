use crate::{field, Backend, RawRecord, SavePolicy, SyncError, SyncResult};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ZoneCopy {
    pub written: u64,
    pub kept: u64,
}

pub fn copy_zone(from: &dyn Backend, to: &dyn Backend) -> SyncResult<ZoneCopy> {
    from.prepare()?;
    to.prepare()?;
    let mut report = ZoneCopy::default();
    let mut token: Option<Vec<u8>> = None;
    loop {
        let page = from.fetch_changes(token.as_deref())?;
        for chunk in page.records.chunks(to.max_batch().max(1)) {
            copy_chunk(to, chunk, &mut report)?;
        }
        if !page.more_coming {
            return Ok(report);
        }
        if page.new_token.is_none() || page.new_token == token {
            return Err(SyncError::Transient(
                "the source did not move to its next page".into(),
            ));
        }
        token = page.new_token;
    }
}

fn copy_chunk(to: &dyn Backend, chunk: &[RawRecord], report: &mut ZoneCopy) -> SyncResult<()> {
    let records: Vec<RawRecord> = chunk
        .iter()
        .map(|record| RawRecord {
            change_tag: None,
            ..record.clone()
        })
        .collect();
    let outcomes = to.save_records(&records, SavePolicy::IfServerUnchanged)?;
    for mut record in records {
        let outcome = outcomes
            .iter()
            .find(|outcome| outcome.record_name == record.record_name)
            .ok_or_else(|| {
                SyncError::Transient("the destination did not answer for a record".into())
            })?;
        match &outcome.result {
            Ok(()) => report.written += 1,
            Err(SyncError::Conflict) => {
                let Some(server) = &outcome.server_record else {
                    return Err(SyncError::Conflict);
                };
                if record.date_ms(field::UPDATED_AT) <= server.date_ms(field::UPDATED_AT) {
                    report.kept += 1;
                    continue;
                }
                record.change_tag = server.change_tag.clone();
                for retried in to.save_records(&[record], SavePolicy::IfServerUnchanged)? {
                    retried.result?;
                    report.written += 1;
                }
            }
            Err(error) => return Err(error.clone()),
        }
    }
    Ok(())
}
