//! The views of the shown cells from the host's readings: which gauge takes which reading, and
//! which of them carry activity. The host reads; names, marks and wording stay with it.

use crate::gauges::{self, Gauge, RingRoles, UsageReading, UsageStyle};
use crate::host::{self, WeeklyRing};
use crate::layout::{self, CellView};

/// The machine's shares used.
#[derive(Clone, Copy, Debug, Default)]
pub struct MachineReading<'a> {
    pub memory: Option<f32>,
    pub processor: Option<f32>,
    /// The memory pressure word of [`gauges::pressure_band`].
    pub pressure: Option<&'a str>,
    pub startup: Option<f32>,
    pub external: Option<f32>,
    /// A second internal disk.
    pub other: Option<f32>,
}

/// Where the running transfer stands.
#[derive(Clone, Copy, Debug, Default)]
pub struct TransferReading {
    pub fraction: Option<f32>,
    pub active: bool,
    pub problem: bool,
    pub held: bool,
    pub complete: bool,
}

/// The account a usage gauge shows, with the tag drawn on its ring.
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub usage: UsageReading,
    pub tag: Option<String>,
}

pub trait Readings {
    /// The key of the mark inside the gauge's ring.
    fn glyph(&self, gauge: Gauge) -> &'static str;
    /// The account `gauge` shows; `None` for a gauge that shows none.
    fn account(&self, gauge: Gauge) -> Option<Account>;
    /// The ring colour while the provider's last turn has just finished.
    fn finished_band(&self, provider: usize) -> Option<u32>;
    fn working(&self, provider: usize) -> bool;
    /// The dots round the transfer gauge, as [`CellView::burst`].
    fn burst(&self) -> Vec<bool>;
}

/// The usage cells' switches, from the host's settings.
pub fn usage_style() -> UsageStyle {
    UsageStyle {
        weekly_headline: host::switch_on("weeklyHeadline") && !layout::headline_outside(),
        pair: host::switch_on("weeklyReading") && host::weekly_ring() != WeeklyRing::Off,
        readings: layout::readings_on(),
    }
}

/// What the rings of `gauge` show, as [`views`] fills them.
pub fn cell_roles(
    gauge: Gauge,
    machine: MachineReading<'_>,
    readings: &impl Readings,
) -> RingRoles {
    match readings.account(gauge) {
        Some(account) => gauges::usage_roles(account.usage, usage_style().weekly_headline),
        None => match gauge {
            Gauge::Cpu => gauges::processor_roles(machine.memory.is_some()),
            Gauge::Disk => gauges::disk_roles(machine.external.is_some()),
            _ => (None, None),
        },
    }
}

/// One view for each of `cells`.
pub fn views(
    cells: &[Gauge],
    machine: MachineReading<'_>,
    transfer: TransferReading,
    readings: &impl Readings,
) -> Vec<CellView> {
    let style = usage_style();
    cells
        .iter()
        .map(|&gauge| {
            let glyph = readings.glyph(gauge);
            match gauge {
                Gauge::Cpu => gauges::processor_cell(
                    glyph,
                    machine.memory,
                    machine.processor,
                    machine.pressure.map(gauges::pressure_band),
                ),
                Gauge::Disk => {
                    gauges::disk_cell(glyph, machine.startup, machine.external, machine.other)
                }
                Gauge::Tools => gauges::plain(glyph),
                Gauge::Send => CellView {
                    warn: layout::minimised_warning(),
                    burst: readings.burst(),
                    ..gauges::transfer_cell(
                        glyph,
                        transfer.fraction,
                        transfer.active,
                        transfer.problem,
                        transfer.held,
                        transfer.complete,
                    )
                },
                Gauge::Claude | Gauge::Codex | Gauge::Profile(_) | Gauge::Account(_) => {
                    let account = readings.account(gauge).unwrap_or_default();
                    let provider = gauge.provider_slot();
                    CellView {
                        band: provider.and_then(|slot| readings.finished_band(slot)),
                        badge: account.tag,
                        working: provider.is_some_and(|slot| readings.working(slot)),
                        ..gauges::usage_cell(glyph, account.usage, style)
                    }
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{BAND_AMPLE, BAND_CRITICAL};

    struct Fixed;

    impl Readings for Fixed {
        fn glyph(&self, _: Gauge) -> &'static str {
            "mark"
        }

        fn account(&self, gauge: Gauge) -> Option<Account> {
            matches!(gauge, Gauge::Claude | Gauge::Account(_)).then(|| Account {
                usage: UsageReading {
                    session: Some(0.25),
                    ..UsageReading::default()
                },
                tag: (gauge == Gauge::Account(0)).then(|| "B".to_string()),
            })
        }

        fn finished_band(&self, provider: usize) -> Option<u32> {
            (provider == 0).then_some(BAND_AMPLE)
        }

        fn working(&self, provider: usize) -> bool {
            provider == 0
        }

        fn burst(&self) -> Vec<bool> {
            vec![true, false]
        }
    }

    #[test]
    fn each_gauge_takes_its_own_reading() {
        let machine = MachineReading {
            memory: Some(0.5),
            processor: Some(0.1),
            pressure: Some("critical"),
            startup: Some(0.8),
            external: Some(0.3),
            other: None,
        };
        let transfer = TransferReading {
            fraction: Some(0.4),
            active: true,
            ..TransferReading::default()
        };
        let cells = [
            Gauge::Cpu,
            Gauge::Disk,
            Gauge::Claude,
            Gauge::Account(0),
            Gauge::Send,
        ];
        let views = views(&cells, machine, transfer, &Fixed);
        assert_eq!(views[0].main, Some(50));
        assert_eq!(views[0].inner, Some(10));
        assert_eq!(views[0].band, Some(BAND_CRITICAL));
        assert_eq!(views[1].main, Some(30));
        assert_eq!(views[1].inner, Some(80));
        assert_eq!(views[2].main, Some(25));
        assert_eq!(views[2].band, Some(BAND_AMPLE));
        assert!(views[2].working);
        assert_eq!(views[3].badge.as_deref(), Some("B"));
        assert_eq!(views[3].band, None);
        assert!(!views[3].working);
        assert_eq!(views[4].main, Some(40));
        assert_eq!(views[4].burst, vec![true, false]);
    }

    #[test]
    fn ring_roles_follow_what_is_known() {
        let machine = MachineReading {
            memory: Some(0.5),
            ..MachineReading::default()
        };
        assert_eq!(
            cell_roles(Gauge::Cpu, machine, &Fixed),
            gauges::processor_roles(true)
        );
        assert_eq!(
            cell_roles(Gauge::Disk, machine, &Fixed),
            gauges::disk_roles(false)
        );
        assert_eq!(cell_roles(Gauge::Tools, machine, &Fixed), (None, None));
    }
}
