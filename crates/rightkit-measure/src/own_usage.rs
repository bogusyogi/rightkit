//! The log fields of a process's own usage beside the budget it is held to. The host owns the
//! sampler, the budget and the log.

use rightkit_child_process::{ProcessUsage, UsageSampler};

/// What a process's own usage is held to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    pub cpu_percent: f64,
    pub resident_mb: u64,
}

const MB: u64 = 1024 * 1024;

fn fields(usage: &ProcessUsage, cpu_percent: f64, budget: Budget) -> Vec<(&'static str, String)> {
    vec![
        ("cpu_percent", format!("{cpu_percent:.2}")),
        ("resident_mb", (usage.resident_bytes / MB).to_string()),
        ("private_mb", (usage.footprint_bytes / MB).to_string()),
        ("budget_cpu_percent", budget.cpu_percent.to_string()),
        ("budget_resident_mb", budget.resident_mb.to_string()),
    ]
}

/// The fields of the report now due, or `result` with why sampling failed; `None` when no
/// report is due.
pub fn report(sampler: &UsageSampler, budget: Budget) -> Option<Vec<(&'static str, String)>> {
    Some(match sampler.due()? {
        Ok((usage, cpu_percent)) => fields(&usage, cpu_percent, budget),
        Err(error) => vec![("result", error.to_string())],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_is_reported_in_whole_megabytes_beside_its_budget() {
        let usage = ProcessUsage {
            resident_bytes: 3 * MB + 1,
            footprint_bytes: 2 * MB,
            ..ProcessUsage::default()
        };
        let budget = Budget {
            cpu_percent: 0.5,
            resident_mb: 25,
        };
        let said: Vec<String> = fields(&usage, 1.239, budget)
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        assert_eq!(
            said.join(" "),
            "cpu_percent=1.24 resident_mb=3 private_mb=2 budget_cpu_percent=0.5 budget_resident_mb=25"
        );
    }
}
