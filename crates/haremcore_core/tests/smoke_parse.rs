//! Integration test: prove serde JSON parsing works against a real fixture
//! file bundled with the crate.

use haremcore_core::{parse_smoke, SmokeFixture};

const FIXTURE: &str = include_str!("fixtures/smoke.json");

#[test]
fn parses_bundled_fixture() {
    let parsed = parse_smoke(FIXTURE).expect("bundled fixture must parse");
    assert_eq!(
        parsed,
        SmokeFixture {
            name: "haremcore-b0".to_string(),
            value: 42,
            tags: vec!["bootstrap".to_string(), "smoke".to_string()],
        }
    );
}

#[test]
fn roundtrips_through_json() {
    let parsed = parse_smoke(FIXTURE).expect("fixture must parse");
    let serialized = serde_json::to_string(&parsed).expect("must serialize");
    let reparsed = parse_smoke(&serialized).expect("re-parse must succeed");
    assert_eq!(parsed, reparsed);
}
