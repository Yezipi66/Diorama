//! Golden / snapshot test: demonstrates the fixture-vs-golden methodology we
//! will reuse for future business logic (composer output, memory records, etc.).
//!
//! If this test fails after an intentional change, update the golden file at
//! `tests/golden/expected_smoke.txt` to match the new rendered output.

use haremcore_core::parse_smoke;

const FIXTURE: &str = include_str!("fixtures/smoke.json");
const GOLDEN: &str = include_str!("golden/expected_smoke.txt");

#[test]
fn rendered_fixture_matches_golden() {
    let parsed = parse_smoke(FIXTURE).expect("fixture must parse");
    let rendered = format!("{parsed:?}");
    assert_eq!(
        rendered.trim(),
        GOLDEN.trim(),
        "rendered output drifted from golden; update tests/golden/expected_smoke.txt if intentional"
    );
}
