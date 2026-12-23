//! Whether two readings can belong to the same account: plan family and weekly reset.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanFamily {
    Free,
    Pro,
    Max,
    Team,
    Enterprise,
}

fn plan_family(raw: &str) -> Option<PlanFamily> {
    let lower = raw.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |wanted: &str| words.contains(&wanted);
    if has("enterprise") {
        Some(PlanFamily::Enterprise)
    } else if has("team") {
        Some(PlanFamily::Team)
    } else if has("max") {
        Some(PlanFamily::Max)
    } else if has("pro") {
        Some(PlanFamily::Pro)
    } else if has("free") {
        Some(PlanFamily::Free)
    } else {
        None
    }
}

/// Whether two plan names are of different known families.
pub fn plans_differ(config_plan: &str, login_plan: &str) -> bool {
    match (plan_family(config_plan), plan_family(login_plan)) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    }
}

const WEEKLY_RESET_TOLERANCE_SECONDS: u64 = 10 * 60;

/// What one limit window says about its weekly reset.
#[derive(Clone, Copy, Debug)]
pub struct Weekly<'a> {
    pub key: &'a str,
    pub unknown: bool,
    pub resets_at: Option<u64>,
}

/// Whether a reading's weekly reset disagrees with the `reference` reading's; `None` when
/// either has no weekly reset to compare.
pub fn weekly_differs<'a>(
    windows: impl IntoIterator<Item = Weekly<'a>>,
    reference: impl IntoIterator<Item = Weekly<'a>>,
    now: u64,
) -> Option<bool> {
    let reference = reference
        .into_iter()
        .find(|w| w.key == "weekly_all" && !w.unknown)
        .and_then(|w| w.resets_at)
        .filter(|reset| *reset > now)?;
    let weeks: Vec<Weekly<'a>> = windows
        .into_iter()
        .filter(|w| w.key.starts_with("weekly_"))
        .collect();
    if weeks.is_empty() {
        return None;
    }
    let agrees = |week: &Weekly<'_>| {
        week.resets_at
            .is_some_and(|reset| reset.abs_diff(reference) <= WEEKLY_RESET_TOLERANCE_SECONDS)
    };
    if let Some(all) = weeks.iter().find(|w| w.key == "weekly_all") {
        return all.resets_at.map(|_| !agrees(all));
    }
    Some(!weeks.iter().any(agrees))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn week(key: &str, reset: u64) -> Weekly<'_> {
        Weekly {
            key,
            unknown: false,
            resets_at: Some(reset),
        }
    }

    #[test]
    fn only_two_known_families_can_differ() {
        assert!(plans_differ("claude_max", "pro"));
        assert!(!plans_differ("Claude Max 20x", "max"));
        assert!(!plans_differ("mystery", "max"));
    }

    #[test]
    fn a_weekly_reset_far_from_the_reference_differs() {
        let reference = [week("weekly_all", 10_000)];
        let near = [week("weekly_all", 10_600)];
        let far = [week("weekly_all", 10_601)];
        assert_eq!(weekly_differs(near, reference, 0), Some(false));
        assert_eq!(weekly_differs(far, reference, 0), Some(true));
        assert_eq!(weekly_differs([], reference, 0), None);
        assert_eq!(weekly_differs(far, reference, 10_000), None);
    }
}
