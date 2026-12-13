#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! C4 of `docs/plans/harness-p0-2026-12.md` (P0-C): `[context] tool_result_max_share`.
//!
//! Names chosen (the plan leaves them open; the implementer must honor them):
//! - `ContextTable.tool_result_max_share: Option<f32>`;
//! - `StrategySelection.tool_result_max_share: Chosen<f32>`, default `0.25`, origin `Default`.
//!
//! Range 0.05 to 0.9 inclusive; a value outside it, in a user or a project file, is an
//! `InvalidField` error naming that file. A project file may only lower it (a higher value is
//! ignored with a warning naming the project file and the key). A user file and
//! `with_trusted_layer` set any in-range value.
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
fn toml(v: &str) -> String {
    format!("[context]\ntool_result_max_share = {v}\n")
}
fn no_env(_: &str) -> Option<String> {
    None
}
fn select(u: Option<&ConfigLayer>, p: Option<&ConfigLayer>) -> StrategySelection {
    StrategySelection::from_sources(u, p, &no_env, &Flags::default())
        .unwrap_or_else(|e| panic!("{e}"))
}
fn select_err(u: Option<&ConfigLayer>, p: Option<&ConfigLayer>) -> ConfigError {
    StrategySelection::from_sources(u, p, &no_env, &Flags::default()).expect_err("should fail")
}
fn file(p: &str) -> Origin {
    Origin::File(p.into())
}
fn share(s: &StrategySelection) -> (f32, Origin) {
    (
        s.tool_result_max_share.value,
        s.tool_result_max_share.origin.clone(),
    )
}
fn warns(s: &StrategySelection, path: &str) -> Vec<String> {
    s.warnings
        .iter()
        .filter(|w| w.path == Path::new(path))
        .map(|w| w.message.clone())
        .collect()
}

#[test]
fn test_c4_the_key_should_parse_into_the_context_table() {
    let l = layer(USER, &toml("0.4"));
    assert_eq!(
        l.config
            .context
            .as_ref()
            .expect("a context table")
            .tool_result_max_share,
        Some(0.4)
    );
    let l = layer(USER, "[context]\nbudget_ratio = 0.4\n");
    assert_eq!(
        l.config
            .context
            .as_ref()
            .expect("a context table")
            .tool_result_max_share,
        None
    );
}

#[test]
fn test_c4_the_default_should_be_a_quarter() {
    assert_eq!(share(&select(None, None)), (0.25, Origin::Default));
}

#[test]
fn test_c4_the_range_ends_should_be_accepted() {
    for v in ["0.05", "0.9"] {
        let u = layer(USER, &toml(v));
        let s = select(Some(&u), None);
        assert_eq!(
            s.tool_result_max_share.value,
            v.parse::<f32>().unwrap(),
            "{v}"
        );
        assert_eq!(s.tool_result_max_share.origin, file(USER));
    }
}

#[test]
fn test_c4_a_value_outside_the_range_should_be_an_error_naming_the_file() {
    for v in ["0.04", "0.0", "0.91", "1.0", "-0.2"] {
        for (path, user) in [(USER, true), (PROJECT, false)] {
            let l = layer(path, &toml(v));
            let e = if user {
                select_err(Some(&l), None)
            } else {
                select_err(None, Some(&l))
            };
            match e {
                ConfigError::InvalidField { path: p, .. } => {
                    assert_eq!(p, Path::new(path), "{v} in {path}")
                }
                other => panic!("{v} in {path}: {other:?}"),
            }
        }
    }
}

#[test]
fn test_c4_a_wrong_type_should_be_an_error_naming_the_file() {
    for raw in [
        "[context]\ntool_result_max_share = \"big\"\n",
        "[context]\ntool_result_max_share = true\n",
    ] {
        match ConfigLayer::from_toml(PROJECT, raw).expect_err(raw) {
            ConfigError::InvalidField { path, .. } => assert_eq!(path, Path::new(PROJECT), "{raw}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn test_c4_a_project_file_should_apply_a_lower_value() {
    let u = layer(USER, &toml("0.5"));
    let p = layer(PROJECT, &toml("0.1"));

    let s = select(Some(&u), Some(&p));

    assert_eq!(share(&s), (0.1, file(PROJECT)));
    assert!(warns(&s, PROJECT).is_empty(), "{:?}", s.warnings);
}

#[test]
fn test_c4_a_project_file_should_ignore_a_higher_value_with_a_warning() {
    let u = layer(USER, &toml("0.2"));
    let p = layer(PROJECT, &toml("0.6"));

    let s = select(Some(&u), Some(&p));

    assert_eq!(share(&s), (0.2, file(USER)));
    let w = warns(&s, PROJECT);
    assert_eq!(w.len(), 1, "{:?}", s.warnings);
    assert!(w[0].contains("tool_result_max_share"), "{w:?}");
}

#[test]
fn test_c4_a_project_value_is_compared_with_the_default_when_the_user_sets_none() {
    let s = select(None, Some(&layer(PROJECT, &toml("0.1"))));
    assert_eq!(share(&s), (0.1, file(PROJECT)));

    let s = select(None, Some(&layer(PROJECT, &toml("0.5"))));
    assert_eq!(share(&s), (0.25, Origin::Default));
    assert_eq!(warns(&s, PROJECT).len(), 1, "{:?}", s.warnings);
}

#[test]
fn test_c4_a_project_value_equal_to_the_current_one_should_neither_warn_nor_change_the_origin() {
    let u = layer(USER, &toml("0.3"));
    let s = select(Some(&u), Some(&layer(PROJECT, &toml("0.3"))));

    assert_eq!(share(&s), (0.3, file(USER)));
    assert!(warns(&s, PROJECT).is_empty(), "{:?}", s.warnings);
}

#[test]
fn test_c4_a_trusted_layer_should_set_any_in_range_value_even_above_the_current_one() {
    let base = select(Some(&layer(USER, &toml("0.1"))), None);

    let s = base
        .with_trusted_layer(&layer(EVAL, &toml("0.8")))
        .unwrap_or_else(|e| panic!("{e}"));

    assert_eq!(share(&s), (0.8, file(EVAL)));
}
