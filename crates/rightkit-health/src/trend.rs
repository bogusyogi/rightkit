//! Trends by a fixed calculation, with units. The calculation is exact integer arithmetic on the recorded
//! quantities: the first and last value by date, their difference, the smallest and largest value and the
//! direction of the difference. Units are never converted: a series that mixes units is refused. Nothing
//! compares a value with a range or a target, so nothing here says a value is good, bad or abnormal.
//!
//! A read for a calculation is authorised like any read of that scope. A model caller may receive the
//! calculated output (it holds no source, no person id and no free text); whether a model may be sent it at
//! all is the egress gate's decision, not this module's.

use crate::access::authorise;
use crate::meta::Status;
use crate::port::{is_visible, Record};
use crate::record::{LabResult, Observation};
use crate::text::{redacted_debug, IsoDate, Quantity, Text};
use crate::{AuthContext, FlowError};
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};

/// A record that carries a measured value.
pub trait Measured: Record {
    fn name(&self) -> &Text;
    fn value(&self) -> Quantity;
    fn unit(&self) -> &Text;
    fn on(&self) -> &IsoDate;
}

impl Measured for LabResult {
    fn name(&self) -> &Text {
        &self.test
    }
    fn value(&self) -> Quantity {
        self.value
    }
    fn unit(&self) -> &Text {
        &self.unit
    }
    fn on(&self) -> &IsoDate {
        &self.as_of
    }
}

impl Measured for Observation {
    fn name(&self) -> &Text {
        &self.kind
    }
    fn value(&self) -> Quantity {
        self.value
    }
    fn unit(&self) -> &Text {
        &self.unit
    }
    fn on(&self) -> &IsoDate {
        &self.as_of
    }
}

/// Which way the last value is from the first. Not a judgement about health.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Rising,
    Falling,
    Unchanged,
}

/// A computed trend: the fixed summary of a series, in one unit.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trend {
    pub name: Text,
    pub unit: Text,
    pub count: u32,
    pub first_on: IsoDate,
    pub last_on: IsoDate,
    pub first: Quantity,
    pub last: Quantity,
    /// `last - first`, in the series' unit.
    pub change: Quantity,
    pub min: Quantity,
    pub max: Quantity,
    pub direction: Direction,
}

redacted_debug!(Trend);

fn to_quantity(value: i128, scale: u8) -> Result<Quantity, FlowError> {
    let mantissa = i64::try_from(value).map_err(|_| FlowError::Overflow)?;
    Quantity::new(mantissa, scale).map_err(FlowError::from)
}

/// Compute the trend of `name` over `records` for the context's subject. Names match ignoring ASCII case.
/// Entered-in-error records and records of another subject are dropped; a corrected result (same source,
/// same date) counts once, at its latest revision. Fewer than two points is [`FlowError::TooFewPoints`], and
/// mixed units are [`FlowError::UnitMismatch`].
pub fn trend<R: Measured>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: &[R],
    name: &Text,
) -> Result<Trend, FlowError> {
    let visibility = authorise(ctx, R::SCOPE, switches, now_ms)?;
    let wanted = name.as_str().to_ascii_lowercase();
    let mut chosen: Vec<&R> = records
        .iter()
        .filter(|r| {
            is_visible(ctx, *r, visibility)
                && r.meta().status != Status::EnteredInError
                && r.name().as_str().to_ascii_lowercase() == wanted
        })
        .collect();
    chosen.sort_by(|a, b| {
        a.on()
            .cmp(b.on())
            .then(a.meta().source_revision.cmp(&b.meta().source_revision))
    });
    let mut series: Vec<&R> = Vec::new();
    for record in chosen {
        let replaces = series.last().is_some_and(|prev| {
            prev.meta().source == record.meta().source && prev.on() == record.on()
        });
        if replaces {
            series.pop();
        }
        series.push(record);
    }
    let (Some(first), Some(last)) = (series.first(), series.last()) else {
        return Err(FlowError::TooFewPoints);
    };
    if series.len() < 2 {
        return Err(FlowError::TooFewPoints);
    }
    if series
        .iter()
        .any(|r| r.unit().as_str() != first.unit().as_str())
    {
        return Err(FlowError::UnitMismatch);
    }
    let scale = series.iter().map(|r| r.value().scale()).max().unwrap_or(0);
    let mut values: Vec<i128> = Vec::with_capacity(series.len());
    for record in &series {
        values.push(record.value().at_scale(scale).ok_or(FlowError::Overflow)?);
    }
    let (Some(&first_value), Some(&last_value)) = (values.first(), values.last()) else {
        return Err(FlowError::TooFewPoints);
    };
    let change = last_value
        .checked_sub(first_value)
        .ok_or(FlowError::Overflow)?;
    let min = values.iter().copied().min().unwrap_or(first_value);
    let max = values.iter().copied().max().unwrap_or(first_value);
    let direction = match change.cmp(&0) {
        std::cmp::Ordering::Greater => Direction::Rising,
        std::cmp::Ordering::Less => Direction::Falling,
        std::cmp::Ordering::Equal => Direction::Unchanged,
    };
    Ok(Trend {
        name: first.name().clone(),
        unit: first.unit().clone(),
        count: u32::try_from(series.len()).map_err(|_| FlowError::Overflow)?,
        first_on: first.on().clone(),
        last_on: last.on().clone(),
        first: to_quantity(first_value, scale)?,
        last: to_quantity(last_value, scale)?,
        change: to_quantity(change, scale)?,
        min: to_quantity(min, scale)?,
        max: to_quantity(max, scale)?,
        direction,
    })
}
