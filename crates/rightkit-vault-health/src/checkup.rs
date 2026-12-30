//! The check-up screen as data: which sections it has, in which order, and which items each one lists. A surface draws
//! this and supplies the wording; it sorts, counts and decides nothing itself. Ids and codes only.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::advice::offers_passkey;
use crate::analyze::HealthInput;
use crate::report::{HealthReport, ItemHealth};

/// One section of the check-up screen, in screen order (most urgent first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    /// Found in the breach corpus.
    Breached,
    /// Sharing a password with another item.
    Reused,
    /// Scoring below 2.
    Weak,
    /// The site offers passkeys and the item has no second factor.
    PasskeyAvailable,
    /// The site offers two-factor sign-in and the item has no TOTP seed.
    TwoFactorAvailable,
    /// The same site and username kept twice.
    Duplicate,
    /// Not changed for a long time. Information only: age alone asks for nothing.
    Old,
}

/// What the screen may say about breaches. Only `Checked` allows "nothing was found".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BreachState {
    /// No lookup answered.
    NotChecked,
    /// Some items with a password have no answer.
    Partial,
    /// Every item with a password was answered.
    Checked,
}

/// One section with at least one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Section {
    pub kind: SectionKind,
    /// The number of items in the section.
    pub count: usize,
    /// The items, one inner list per group. Reused and duplicate sections group items that belong together; every other
    /// section has one item per list. Input order.
    pub groups: Vec<Vec<String>>,
}

/// The whole screen. An empty section is left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckUp {
    /// Items looked at.
    pub items: usize,
    /// Items that need a step: in any section but `Duplicate` and `Old`. Each item counted once.
    pub needs_attention: usize,
    pub breach: BreachState,
    pub sections: Vec<Section>,
}

/// Lays out a report made from the same `items` (same order), after or without the breach check.
pub fn check_up(report: &HealthReport, items: &[HealthInput]) -> CheckUp {
    let rows: Vec<(&ItemHealth, &HealthInput)> = report.items.iter().zip(items).collect();
    let mut sections = Vec::new();

    let mut push = |kind: SectionKind, groups: Vec<Vec<String>>| {
        let count = groups.iter().map(Vec::len).sum();
        if count > 0 {
            sections.push(Section {
                kind,
                count,
                groups,
            });
        }
    };
    let singles = |wanted: &dyn Fn(&ItemHealth, &HealthInput) -> bool| -> Vec<Vec<String>> {
        rows.iter()
            .filter(|(health, input)| wanted(health, input))
            .map(|(health, _)| vec![health.item_id.clone()])
            .collect()
    };
    let grouped = |label: &dyn Fn(&ItemHealth) -> Option<&String>| -> Vec<Vec<String>> {
        let mut by_label: BTreeMap<&String, (usize, Vec<String>)> = BTreeMap::new();
        for (index, (health, _)) in rows.iter().enumerate() {
            if let Some(name) = label(health) {
                by_label
                    .entry(name)
                    .or_insert_with(|| (index, Vec::new()))
                    .1
                    .push(health.item_id.clone());
            }
        }
        let mut groups: Vec<(usize, Vec<String>)> = by_label.into_values().collect();
        groups.sort_by_key(|(first, _)| *first);
        groups.into_iter().map(|(_, members)| members).collect()
    };
    let passkey = |input: &HealthInput| input.origins.iter().any(|o| offers_passkey(o));

    push(
        SectionKind::Breached,
        singles(&|h, _| h.breached == Some(true)),
    );
    push(SectionKind::Reused, grouped(&|h| h.reused_group.as_ref()));
    push(SectionKind::Weak, singles(&|h, _| h.weak));
    push(
        SectionKind::PasskeyAvailable,
        singles(&|h, i| h.missing_2fa_hint && passkey(i)),
    );
    push(
        SectionKind::TwoFactorAvailable,
        singles(&|h, i| h.missing_2fa_hint && !passkey(i)),
    );
    push(
        SectionKind::Duplicate,
        grouped(&|h| h.duplicate_group.as_ref()),
    );
    push(SectionKind::Old, singles(&|h, _| h.old));

    let needs_attention = rows
        .iter()
        .filter(|(h, _)| {
            h.breached == Some(true) || h.weak || h.reused_group.is_some() || h.missing_2fa_hint
        })
        .count();

    let with_password = rows.iter().filter(|(_, i)| !i.password.is_empty());
    let (answered, unanswered) = with_password.fold((0usize, 0usize), |(yes, no), (h, _)| {
        if h.breached.is_some() {
            (yes + 1, no)
        } else {
            (yes, no + 1)
        }
    });
    let breach = match (answered, unanswered) {
        (0, _) => BreachState::NotChecked,
        (_, 0) => BreachState::Checked,
        _ => BreachState::Partial,
    };

    CheckUp {
        items: rows.len(),
        needs_attention,
        breach,
        sections,
    }
}

#[cfg(test)]
mod tests {
    use zeroize::Zeroizing;

    use super::*;
    use crate::analyze::analyze;
    use crate::breach::{apply_breach_check, BreachChecker, BreachScanner, RangeEntry};
    use crate::error::BreachError;

    /// The published range line for the word `password` (SHA-1 5BAA6 1E4C9…), and nothing for other prefixes.
    struct KnownBreached;

    impl BreachChecker for KnownBreached {
        fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
            Ok(if prefix == "5BAA6" {
                vec![RangeEntry {
                    suffix: "1E4C9B93F3F0682250B6CF8331B7EE68FD8".to_string(),
                    count: 1,
                }]
            } else {
                Vec::new()
            })
        }
    }

    fn login(id: &str, password: &str, origin: &str) -> HealthInput {
        let mut input = HealthInput::new(id, Zeroizing::new(password.to_string()));
        input.origins = vec![origin.to_string()];
        input
    }

    fn ids(screen: &CheckUp, kind: SectionKind) -> Vec<Vec<String>> {
        screen
            .sections
            .iter()
            .filter(|s| s.kind == kind)
            .flat_map(|s| s.groups.clone())
            .collect()
    }

    #[test]
    fn a_known_breached_password_heads_the_screen() {
        let items = vec![
            login("strong", "Xq7!vR2#mT9@pL4$", "https://example.org"),
            login("breached", "password", "https://example.net"),
        ];
        let mut report = analyze(&items);
        let before = check_up(&report, &items);
        assert_eq!(before.breach, BreachState::NotChecked);
        assert!(ids(&before, SectionKind::Breached).is_empty());

        apply_breach_check(&mut report, &items, &BreachScanner::new(&KnownBreached));
        let screen = check_up(&report, &items);
        assert_eq!(screen.breach, BreachState::Checked);
        assert_eq!(
            screen.sections.first().map(|s| s.kind),
            Some(SectionKind::Breached)
        );
        assert_eq!(ids(&screen, SectionKind::Breached), [["breached"]]);
        assert_eq!(screen.needs_attention, 1);
    }

    #[test]
    fn reused_passwords_are_grouped_and_an_item_is_counted_once() {
        let items = vec![
            login("a", "Xq7!vR2#mT9@pL4$", "https://github.com"),
            login("b", "Hy3$kW8!nB5&zC1*", "https://gitlab.com"),
            login("c", "Xq7!vR2#mT9@pL4$", "https://example.org"),
            login("d", "Hy3$kW8!nB5&zC1*", "https://example.net"),
        ];
        let screen = check_up(&analyze(&items), &items);
        assert_eq!(ids(&screen, SectionKind::Reused), [["a", "c"], ["b", "d"]]);
        assert_eq!(ids(&screen, SectionKind::PasskeyAvailable), [["a"]]);
        assert_eq!(ids(&screen, SectionKind::TwoFactorAvailable), [["b"]]);
        assert_eq!(screen.needs_attention, 4);
    }
}
