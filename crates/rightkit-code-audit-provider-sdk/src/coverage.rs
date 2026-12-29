use rightkit_evidence_contracts::Coverage;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageAssessment {
    pub coverage: Coverage,
    pub complete: bool,
    pub gaps: Vec<String>,
}

impl CoverageAssessment {
    pub fn is_complete(&self) -> bool {
        self.complete
    }
}

pub fn normalize_coverage(
    reported: Option<&Coverage>,
    denominator_digest: impl Into<String>,
    expected: u64,
) -> CoverageAssessment {
    let denominator_digest = denominator_digest.into();
    let (examined, mut gaps) = match reported {
        Some(value) => (value.examined, value.gaps.clone()),
        None => (0, vec!["provider-denominator-unreported".into()]),
    };
    if let Some(value) = reported {
        if value.denominator_digest != denominator_digest {
            gaps.push(format!(
                "provider-denominator-digest-mismatch:{}/{}",
                value.denominator_digest, denominator_digest
            ));
        }
        if value.expected != expected {
            gaps.push(format!(
                "provider-denominator-mismatch:{}/{}",
                value.expected, expected
            ));
        }
    }
    if examined < expected {
        gaps.push(format!(
            "provider-denominator-incomplete:{}/{}",
            examined, expected
        ));
    } else if examined > expected {
        gaps.push(format!(
            "provider-denominator-overcount:{}/{}",
            examined, expected
        ));
    }
    gaps.sort();
    gaps.dedup();
    let coverage = Coverage {
        denominator_digest,
        expected,
        examined,
        gaps: gaps.clone(),
    };
    CoverageAssessment {
        complete: gaps.is_empty() && examined == expected,
        coverage,
        gaps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(ch: &str) -> String {
        format!("sha256:{}", ch.repeat(64))
    }

    #[test]
    fn matching_report_is_complete_with_no_gaps() {
        let d = digest("a");
        let reported = Coverage {
            denominator_digest: d.clone(),
            expected: 12,
            examined: 12,
            gaps: Vec::new(),
        };
        let assessment = normalize_coverage(Some(&reported), d.clone(), 12);
        assert!(assessment.is_complete());
        assert!(assessment.gaps.is_empty());
        assert_eq!(assessment.coverage.denominator_digest, d);
        assert_eq!(assessment.coverage.expected, 12);
        assert_eq!(assessment.coverage.examined, 12);
    }

    #[test]
    fn digest_mismatched_report_is_incomplete_and_records_gap() {
        let expected_digest = digest("a");
        let other_digest = digest("b");
        let reported = Coverage {
            denominator_digest: other_digest.clone(),
            expected: 12,
            examined: 12,
            gaps: Vec::new(),
        };
        let assessment = normalize_coverage(Some(&reported), expected_digest.clone(), 12);
        assert!(!assessment.is_complete());
        assert!(assessment.gaps.iter().any(|g| {
            g.starts_with("provider-denominator-digest-mismatch:")
                && g.contains(&other_digest)
                && g.contains(&expected_digest)
        }));
        assert_eq!(assessment.coverage.gaps, assessment.gaps);
    }

    #[test]
    fn overcounted_report_is_incomplete_and_records_overcount_gap() {
        let d = digest("a");
        let reported = Coverage {
            denominator_digest: d.clone(),
            expected: 12,
            examined: 15,
            gaps: Vec::new(),
        };
        let assessment = normalize_coverage(Some(&reported), d, 12);
        assert!(!assessment.is_complete());
        assert!(assessment
            .gaps
            .iter()
            .any(|g| g == "provider-denominator-overcount:15/12"));
        assert_eq!(assessment.coverage.gaps, assessment.gaps);
    }
}
