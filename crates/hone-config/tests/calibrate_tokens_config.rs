#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! B5 of `docs/plans/harness-p0-2026-12.md` (P0-B): `[context] calibrate_tokens = true | false`.
//!
//! Names chosen here (the plan leaves them open; the implementer must honor them):
//! - `ContextTable.calibrate_tokens: Option<bool>`;
//! - `StrategySelection.calibrate_tokens: Chosen<bool>`, default `true` with origin `Default`.
//!
//! Narrowing rule: a user file and `with_trusted_layer` set either value; a project file may
//! turn it off, but cannot turn it back on when the user file turned it off (ignored with a
//! warning naming the project file and the key).
//!
//! The whole file fails to compile until the new field exists: that is the contract adding it.

use std::path::Path;

use hone_config::ConfigError;
use hone_config::resolve::ConfigLayer;
use hone_config::strategy::{Flags, Origin, StrategySelection};

const USER: &str = "/home/u/.config/hone/config.toml";
const PROJECT: &str = "/repo/.hone/config.toml";
const EVAL: &str = "/home/u/evals/profile.toml";

fn layer(path: &str, raw: &str) -> ConfigLayer {
    ConfigLayer::from_toml(path, raw).unwrap_or_else(|e| panic!("fixture should parse: {e}\n{raw}"))
}
fn no_env(_: &str) -> Option<String> {
    None
}
fn select(u: Option<&ConfigLayer>, p: Option<&ConfigLayer>) -> StrategySelection {
    StrategySelection::from_sources(u, p, &no_env, &Flags::default())
        .unwrap_or_else(|e| panic!("{e}"))
}
fn file(p: &str) -> Origin {
    Origin::File(p.into())
}
fn calibrate(s: &StrategySelection) -> (bool, Origin) {
    (s.calibrate_tokens.value, s.calibrate_tokens.origin.clone())
}
fn warns(s: &StrategySelection, path: &str) -> Vec<String> {
    s.warnings
        .iter()
        .filter(|w| w.path == Path::new(path))
        .map(|w| w.message.clone())
        .collect()
}

#[test]
fn test_b5_the_key_should_parse_into_the_context_table() {
    for (raw, want) in [
        ("[context]\ncalibrate_tokens = false\n", Some(false)),
        ("[context]\ncalibrate_tokens = true\n", Some(true)),
        ("[context]\nbudget_ratio = 0.4\n", None),
    ] {
        let l = layer(USER, raw);
        assert_eq!(
            l.config
                .context
                .as_ref()
                .expect("a context table")
                .calibrate_tokens,
            want,
            "{raw}"
        );
    }
}

#[test]
fn test_b5_a_wrong_type_should_be_an_error_naming_the_file() {
    for raw in [
        "[context]\ncalibrate_tokens = \"no\"\n",
        "[context]\ncalibrate_tokens = 0\n",
    ] {
        match ConfigLayer::from_toml(PROJECT, raw).expect_err(raw) {
            ConfigError::InvalidField { path, .. } => assert_eq!(path, Path::new(PROJECT), "{raw}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn test_b5_the_default_should_be_on() {
    assert_eq!(calibrate(&select(None, None)), (true, Origin::Default));
}

#[test]
fn test_b5_the_user_file_can_turn_it_off_and_on() {
    let u = layer(USER, "[context]\ncalibrate_tokens = false\n");
    assert_eq!(calibrate(&select(Some(&u), None)), (false, file(USER)));

    let u = layer(USER, "[context]\ncalibrate_tokens = true\n");
    assert!(select(Some(&u), None).calibrate_tokens.value);
}

#[test]
fn test_b5_a_project_file_can_turn_it_off() {
    let p = layer(PROJECT, "[context]\ncalibrate_tokens = false\n");

    let s = select(None, Some(&p));
    assert_eq!(calibrate(&s), (false, file(PROJECT)));
    assert!(warns(&s, PROJECT).is_empty(), "{:?}", s.warnings);

    let u = layer(USER, "[context]\ncalibrate_tokens = true\n");
    assert_eq!(
        calibrate(&select(Some(&u), Some(&p))),
        (false, file(PROJECT))
    );
}

#[test]
fn test_b5_a_project_file_cannot_turn_it_back_on_after_the_user_file_turned_it_off() {
    let u = layer(USER, "[context]\ncalibrate_tokens = false\n");
    let p = layer(PROJECT, "[context]\ncalibrate_tokens = true\n");

    let s = select(Some(&u), Some(&p));

    assert_eq!(calibrate(&s), (false, file(USER)));
    let w = warns(&s, PROJECT);
    assert_eq!(w.len(), 1, "{:?}", s.warnings);
    assert!(w[0].contains("calibrate_tokens"), "{w:?}");
}

#[test]
fn test_b5_a_project_file_that_says_on_changes_nothing_when_the_default_is_on() {
    let p = layer(PROJECT, "[context]\ncalibrate_tokens = true\n");

    let s = select(None, Some(&p));

    assert!(s.calibrate_tokens.value);
}

#[test]
fn test_b5_a_trusted_layer_can_set_either_value() {
    let off = layer(EVAL, "[context]\ncalibrate_tokens = false\n");
    let s = StrategySelection::from_sources(None, None, &no_env, &Flags::default())
        .unwrap()
        .with_trusted_layer(&off)
        .unwrap();
    assert!(!s.calibrate_tokens.value);

    let u = layer(USER, "[context]\ncalibrate_tokens = false\n");
    let on = layer(EVAL, "[context]\ncalibrate_tokens = true\n");
    let s = StrategySelection::from_sources(Some(&u), None, &no_env, &Flags::default())
        .unwrap()
        .with_trusted_layer(&on)
        .unwrap();
    assert!(s.calibrate_tokens.value);
}
