use super::*;

#[test]
fn long_diffs_are_cut_on_a_char_boundary() {
    let diff = "é".repeat(DIFF_LIMIT);
    let c = Changes::new("main".into(), "run".into(), diff);
    assert!(c.truncated);
    assert!(c.diff.len() <= DIFF_LIMIT);
    let short = Changes::new("main".into(), "run".into(), "+a".into());
    assert!(!short.truncated);
}

fn finding(id: &str, severity: ReviewSeverity) -> ReviewFinding {
    ReviewFinding {
        id: id.into(),
        severity,
        confidence: 0.5,
        file: None,
        line: None,
        title: "t".into(),
        detail: None,
        blocking: false,
        basis: None,
        verify: None,
    }
}

#[test]
fn findings_are_numbered_and_keep_their_id_across_rounds() {
    let mut seq = 0;
    let mut first = vec![
        finding("", ReviewSeverity::P0),
        finding("", ReviewSeverity::P2),
    ];
    number_findings(&mut first, &[], &mut seq);
    assert_eq!(
        first.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        ["F1", "F2"]
    );
    // The next round carries F2 over, invents one new finding, and claims an id that is not
    // there (it gets a new number, not the id).
    let mut second = vec![
        finding("F2", ReviewSeverity::P1),
        finding("", ReviewSeverity::P3),
        finding("F9", ReviewSeverity::P3),
    ];
    number_findings(&mut second, &first, &mut seq);
    assert_eq!(
        second.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        ["F2", "F3", "F4"]
    );
}

#[test]
fn blocking_defaults_to_p0_and_p1() {
    let input = |severity, blocking| FindingInput {
        id: None,
        severity,
        confidence: 0.9,
        file: None,
        line: None,
        title: "x".into(),
        detail: None,
        blocking,
        basis: None,
        verify: None,
    };
    assert!(input(ReviewSeverity::P0, None).into_finding().blocking);
    assert!(input(ReviewSeverity::P1, None).into_finding().blocking);
    assert!(!input(ReviewSeverity::P2, None).into_finding().blocking);
    assert!(
        !input(ReviewSeverity::P0, Some(false))
            .into_finding()
            .blocking
    );
}
