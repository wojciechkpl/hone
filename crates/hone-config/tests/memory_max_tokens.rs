#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! C1-C4 of `docs/plans/recall-token-budget-2026-12.md`: the `[memory] max_tokens` key.
//!
//! - C1: the key parses into `MemoryTable.max_tokens: Option<u32>`.
//! - C2: `MEMORY_MAX_TOKENS_RANGE` (200..=32000) and `DEFAULT_MEMORY_MAX_TOKENS` (2000).
//! - C3: a value outside the range, in a user or a project file, is an `InvalidField`
//!   error naming that file, with the reason `memory.max_tokens = {t} must be between 200
//!   and 32000`.
//! - C4: `StrategySelection.memory_max_tokens: Chosen<u32>` (default 2000, origin
//!   `Default`); a user file and `with_trusted_layer` set any in-range value; a project file
//!   may only lower it (a higher value is ignored with a warning naming the project file).

use std::path::Path;

use hone_config::ConfigError;
use hone_config::resolve::ConfigLayer;
use hone_config::strategy::{
    DEFAULT_MEMORY_MAX_TOKENS, Flags, MEMORY_MAX_TOKENS_RANGE, Origin, StrategySelection,
};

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
fn select_err(u: Option<&ConfigLayer>, p: Option<&ConfigLayer>) -> ConfigError {
    StrategySelection::from_sources(u, p, &no_env, &Flags::default()).expect_err("should fail")
}
fn file(p: &str) -> Origin {
    Origin::File(p.into())
}
fn warns(s: &StrategySelection, path: &str) -> Vec<String> {
    s.warnings
        .iter()
        .filter(|w| w.path == Path::new(path))
        .map(|w| w.message.clone())
        .collect()
}
fn chosen(s: &StrategySelection) -> (u32, Origin) {
    (
        s.memory_max_tokens.value,
        s.memory_max_tokens.origin.clone(),
    )
}

#[test]
fn test_c1_max_tokens_should_parse_into_the_memory_table() {
    let l = layer(USER, "[memory]\nmax_tokens = 1234\n");
    assert_eq!(
        l.config.memory.as_ref().expect("a memory table").max_tokens,
        Some(1234)
    );

    let l = layer(USER, "[memory]\ntop_k = 3\n");
    assert_eq!(
        l.config.memory.as_ref().expect("a memory table").max_tokens,
        None
    );
}

#[test]
fn test_c1_a_wrong_type_should_be_an_error_naming_the_file() {
    for raw in [
        "[memory]\nmax_tokens = \"big\"\n",
        "[memory]\nmax_tokens = 2.5\n",
        "[memory]\nmax_tokens = -5\n",
    ] {
        match ConfigLayer::from_toml(PROJECT, raw).expect_err(raw) {
            ConfigError::InvalidField { path, .. } => assert_eq!(path, Path::new(PROJECT), "{raw}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn test_c2_the_range_and_the_default_should_be_exported() {
    assert_eq!(*MEMORY_MAX_TOKENS_RANGE.start(), 200);
    assert_eq!(*MEMORY_MAX_TOKENS_RANGE.end(), 32_000);
    assert_eq!(DEFAULT_MEMORY_MAX_TOKENS, 2000);
    let _: std::ops::RangeInclusive<u32> = MEMORY_MAX_TOKENS_RANGE;
    let _: u32 = DEFAULT_MEMORY_MAX_TOKENS;
}

#[test]
fn test_c3_a_value_outside_the_range_should_fail_naming_the_user_file_and_the_range() {
    for t in [0u32, 99, 100, 199, 32_001, 100_000] {
        let raw = format!("[memory]\nmax_tokens = {t}\n");
        match select_err(Some(&layer(USER, &raw)), None) {
            ConfigError::InvalidField { path, reason } => {
                assert_eq!(path, Path::new(USER), "{raw}");
                assert!(
                    reason.contains(&format!(
                        "memory.max_tokens = {t} must be between 200 and 32000"
                    )),
                    "{raw}: {reason}"
                );
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn test_c3_a_value_outside_the_range_should_fail_naming_the_project_file() {
    for t in [150u32, 32_001] {
        let raw = format!("[memory]\nmax_tokens = {t}\n");
        match select_err(None, Some(&layer(PROJECT, &raw))) {
            ConfigError::InvalidField { path, reason } => {
                assert_eq!(path, Path::new(PROJECT), "{raw}");
                assert!(
                    reason.contains(&format!(
                        "memory.max_tokens = {t} must be between 200 and 32000"
                    )),
                    "{raw}: {reason}"
                );
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn test_c3_the_bounds_themselves_should_be_accepted() {
    for t in [200u32, 32_000] {
        let s = select(
            Some(&layer(USER, &format!("[memory]\nmax_tokens = {t}\n"))),
            None,
        );
        assert_eq!(chosen(&s), (t, file(USER)));
    }
}

#[test]
fn test_c4_the_default_should_be_2000_with_the_default_origin() {
    let s = select(None, None);
    assert_eq!(chosen(&s), (2000, Origin::Default));
    // a memory table without the key changes nothing
    let s = select(Some(&layer(USER, "[memory]\ntop_k = 3\n")), None);
    assert_eq!(chosen(&s), (2000, Origin::Default));
}

#[test]
fn test_c4_the_user_file_should_set_any_in_range_value_up_or_down() {
    for t in [200u32, 1500, 5000, 32_000] {
        let s = select(
            Some(&layer(USER, &format!("[memory]\nmax_tokens = {t}\n"))),
            None,
        );
        assert_eq!(chosen(&s), (t, file(USER)));
    }
}

#[test]
fn test_c4_a_trusted_layer_should_set_any_in_range_value_even_above_the_current_one() {
    let base = select(Some(&layer(USER, "[memory]\nmax_tokens = 1000\n")), None);
    let s = base
        .with_trusted_layer(&layer(EVAL, "[memory]\nmax_tokens = 20000\n"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(chosen(&s), (20_000, file(EVAL)));
}

#[test]
fn test_c4_a_trusted_layer_with_an_out_of_range_value_should_fail() {
    let e = select(None, None)
        .with_trusted_layer(&layer(EVAL, "[memory]\nmax_tokens = 50\n"))
        .expect_err("out of range");
    match e {
        ConfigError::InvalidField { path, reason } => {
            assert_eq!(path, Path::new(EVAL));
            assert!(
                reason.contains("memory.max_tokens = 50 must be between 200 and 32000"),
                "{reason}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_c4_a_project_file_should_apply_a_lower_value() {
    let u = layer(USER, "[memory]\nmax_tokens = 3000\n");
    let s = select(
        Some(&u),
        Some(&layer(PROJECT, "[memory]\nmax_tokens = 800\n")),
    );
    assert_eq!(chosen(&s), (800, file(PROJECT)));
    assert!(warns(&s, PROJECT).is_empty(), "{:?}", s.warnings);
}

#[test]
fn test_c4_a_project_file_should_ignore_a_higher_value_with_the_exact_warning() {
    let u = layer(USER, "[memory]\nmax_tokens = 3000\n");
    let s = select(
        Some(&u),
        Some(&layer(PROJECT, "[memory]\nmax_tokens = 9000\n")),
    );
    assert_eq!(chosen(&s), (3000, file(USER)));
    assert_eq!(
        warns(&s, PROJECT),
        [
            "memory.max_tokens = 9000 is higher than the current limit; ignored (a project file can only lower it)"
        ]
    );
}

#[test]
fn test_c4_a_project_file_equal_to_the_current_value_should_neither_warn_nor_change_the_origin() {
    let u = layer(USER, "[memory]\nmax_tokens = 3000\n");
    let s = select(
        Some(&u),
        Some(&layer(PROJECT, "[memory]\nmax_tokens = 3000\n")),
    );
    assert_eq!(chosen(&s), (3000, file(USER)));
    assert!(warns(&s, PROJECT).is_empty(), "{:?}", s.warnings);
}

#[test]
fn test_c4_a_project_value_is_compared_with_the_default_when_the_user_sets_none() {
    let s = select(None, Some(&layer(PROJECT, "[memory]\nmax_tokens = 1500\n")));
    assert_eq!(chosen(&s), (1500, file(PROJECT)));

    let s = select(None, Some(&layer(PROJECT, "[memory]\nmax_tokens = 4000\n")));
    assert_eq!(chosen(&s), (2000, Origin::Default));
    assert_eq!(warns(&s, PROJECT).len(), 1, "{:?}", s.warnings);
    assert!(
        warns(&s, PROJECT)[0].contains("memory.max_tokens = 4000 is higher than the current limit")
    );
}

#[test]
fn test_c4_max_tokens_should_not_disturb_the_other_memory_keys() {
    let s = select(
        Some(&layer(USER, "[memory]\ntop_k = 7\nmax_tokens = 900\n")),
        None,
    );
    assert_eq!(chosen(&s), (900, file(USER)));
    assert_eq!((s.top_k.value, s.top_k.origin.clone()), (7, file(USER)));
}
