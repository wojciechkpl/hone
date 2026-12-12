#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C of `docs/plans/harness-p0-2026-12.md`: cap a single tool result (C1-C3, C5).
//!
//! Setup: model `mock:test` is unknown, so the request budget is 64,000 tokens and the default
//! `tool_result_max_share` 0.25 gives a cap of 16,000 tokens (Hone's cl100k estimate). With a
//! learned ratio r the request budget is 64,000 / r, and the cap 16,000 / r (C1: the ratio is
//! applied once, through the budget).
//!
//! What a model sees: the tool-result message is `serde_json::to_string(value)`. A text result
//! (a JSON string) is cut inside the string, so the message stays a JSON string; the tests read
//! the "visible" text (the string inside, or the content itself if it is not JSON) and look for
//! the marker there. Assumptions the implementer must honor:
//! - `{P}` in the marker is `share x 100` printed as a whole number when it is one (25);
//! - `{N}` is the number of Hone-estimated tokens removed, to within 15%;
//! - the marker may be surrounded by newlines; head and tail are everything outside it.
//!
//! Compiles against today's API: the receipt field is read from JSON.

mod calibration_support;

use std::sync::Arc;

use calibration_support::*;
use hone_config::policy::{CompiledPolicy, PolicyContext, builtin_rules};
use hone_core::{PolicyConfig, estimate_text_tokens};
use serde_json::{Value, json};

const CAP: u32 = 16_000;

fn text(s: &str) -> Out {
    Out::Value(json!(s))
}

/// One parallel (read-only) call to `name`, then a text answer.
fn one_call(name: &'static str, read_only: bool, out: Out) -> CapRig {
    let provider = ToolScript::new(vec![vec![tool_call("c1", name)]], None);
    cap_rig(provider, vec![tool(name, read_only, out)])
}

async fn visible_result(r: &CapRig) -> String {
    let _ = r.turn("go").await;
    visible(&r.tool_message("c1"))
}

fn check_proportions(source: &str, cut: &Cut, cap: u32) {
    let head = estimate_text_tokens(&cut.head) as f64;
    let tail = estimate_text_tokens(&cut.tail) as f64;
    let cap = cap as f64;
    assert!(
        (0.62 * cap..=0.72 * cap).contains(&head),
        "head is about 70% of the cap ({cap}): {head}"
    );
    assert!(
        (0.25 * cap..=0.32 * cap).contains(&tail),
        "tail is about 30% of the cap ({cap}): {tail}"
    );
    let removed = estimate_text_tokens(source) as f64 - head - tail;
    assert!(
        (cut.n as f64 - removed).abs() <= 0.15 * removed,
        "N = {} should be about the {removed} tokens removed",
        cut.n
    );
}

// ---- C1 ------------------------------------------------------------------------------------

#[tokio::test]
async fn test_c1_a_result_over_the_cap_should_be_cut_and_one_under_it_left_alone() {
    let small = lines_of(12_000);
    let big = lines_of(40_000);
    let provider = ToolScript::new(
        vec![vec![
            tool_call("small", "par_small"),
            tool_call("big", "par_big"),
        ]],
        None,
    );
    let r = cap_rig(
        provider,
        vec![
            tool("par_small", true, text(&small)),
            tool("par_big", true, text(&big)),
        ],
    );

    let _ = r.turn("go").await;

    assert_eq!(
        r.tool_message("small"),
        serde_json::to_string(&json!(small)).unwrap(),
        "under the cap: untouched"
    );
    let big_text = visible(&r.tool_message("big"));
    assert!(
        split_at_marker(&big_text, "25").is_some(),
        "over the cap: cut"
    );
    assert!(estimate_text_tokens(&big_text) <= CAP);
}

#[tokio::test]
async fn test_c1_a_learned_ratio_should_shrink_the_cap() {
    // Learn 1.6 on a plain turn: the budget is 64,000 / 1.6 = 40,000 and the cap 10,000.
    let result = lines_of(12_000);
    let provider = ToolScript::new(vec![vec![], vec![tool_call("c1", "par_tool")]], Some(1.6));
    let r = cap_rig(provider, vec![tool("par_tool", true, text(&result))]);
    r.fill_to("a", 3_000).await;
    let _ = r.turn("warm up").await;

    let _ = r.turn("now the tool").await;

    let seen = visible(&r.tool_message("c1"));
    let cut = split_at_marker(&seen, "25").expect("12K tokens is over a 10K cap");
    check_proportions(&result, &cut, 10_000);

    // Control: the same result on a fresh agent (ratio 1.0, cap 16K) is not cut.
    let fresh = one_call("par_tool", true, text(&result));
    assert!(split_at_marker(&visible_result(&fresh).await, "25").is_none());
}

// ---- C2 ------------------------------------------------------------------------------------

#[tokio::test]
async fn test_c2_the_cut_should_keep_70_percent_head_30_percent_tail_on_line_boundaries() {
    let source = lines_of(40_000);
    let r = one_call("par_tool", true, text(&source));

    let seen = visible_result(&r).await;

    let cut = split_at_marker(&seen, "25").expect("cut");
    check_proportions(&source, &cut, CAP);
    let (src, tail) = (
        source.trim_end_matches('\n'),
        cut.tail.trim_end_matches('\n'),
    );
    assert!(
        src.starts_with(&cut.head),
        "head is the start of the result"
    );
    assert!(
        src[cut.head.len()..].starts_with('\n'),
        "the head ends at the end of a line"
    );
    assert!(src.ends_with(tail), "tail is the end of the result");
    assert!(
        src[..src.len() - tail.len()].ends_with('\n'),
        "the tail starts at the start of a line"
    );
}

#[tokio::test]
async fn test_c2_the_cut_should_fall_on_utf8_character_boundaries() {
    let source = multibyte_of(40_000);
    let r = one_call("par_tool", true, text(&source));

    let seen = visible_result(&r).await;

    assert!(!seen.contains('\u{FFFD}'), "no replacement character");
    let cut = split_at_marker(&seen, "25").expect("cut");
    assert!(
        source.starts_with(&cut.head),
        "head is a prefix of the result"
    );
    assert!(
        source.ends_with(&cut.tail),
        "tail is a suffix of the result"
    );
    check_proportions(&source, &cut, CAP);
}

#[tokio::test]
async fn test_c2_a_json_result_should_have_only_its_longest_strings_cut_and_stay_valid_json() {
    let stdout = lines_of(40_000);
    let out = Out::Value(json!({
        "stdout": stdout,
        "stderr": "warning: something small",
        "exit_code": 2,
    }));
    let r = one_call("par_tool", true, out);
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v: Value = serde_json::from_str(&content).expect("the result is still valid JSON");
    assert_eq!(v["exit_code"], 2);
    assert_eq!(v["stderr"], "warning: something small");
    let cut =
        split_at_marker(v["stdout"].as_str().unwrap(), "25").expect("stdout carries the marker");
    assert!(stdout.starts_with(&cut.head));
    assert!(
        stdout
            .trim_end_matches('\n')
            .ends_with(cut.tail.trim_end_matches('\n'))
    );
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "cut to about the cap"
    );
}

// ---- C3 ------------------------------------------------------------------------------------

#[tokio::test]
async fn test_c3_the_cap_should_apply_in_the_sequential_path_too() {
    let source = lines_of(40_000);
    let r = one_call("seq_tool", false, text(&source));

    let seen = visible_result(&r).await;

    assert!(
        split_at_marker(&seen, "25").is_some(),
        "sequential dispatch is capped"
    );
    assert!(estimate_text_tokens(&seen) <= CAP);
}

#[tokio::test]
async fn test_c3_the_cap_should_apply_to_an_mcp_layer_tool() {
    let source = lines_of(40_000);
    let provider = ToolScript::new(vec![vec![tool_call("c1", "mcp_tool")]], None);
    let t: Box<dyn hone_tools::Tool> = Box::new(BigTool {
        name: "mcp_tool",
        read_only: true,
        mcp: true,
        out: text(&source),
    });
    let r = cap_rig(provider, vec![t]);

    let seen = visible_result(&r).await;

    assert!(split_at_marker(&seen, "25").is_some());
}

#[tokio::test]
async fn test_c3_the_cap_should_apply_to_error_results() {
    for read_only in [true, false] {
        let r = one_call("err_tool", read_only, Out::Error(lines_of(40_000)));
        let _ = r.turn("go").await;

        let content = r.tool_message("c1");

        assert!(
            visible(&content).contains("[hone: cut about ")
                || content.contains("[hone: cut about "),
            "read_only={read_only}: an error message is capped too: {} tokens",
            estimate_text_tokens(&content)
        );
        assert!(
            estimate_text_tokens(&content) <= CAP,
            "read_only={read_only}"
        );
    }
}

fn redacting_policy() -> PolicyConfig {
    let dir = std::env::temp_dir();
    let context = PolicyContext::for_platform(dir, None);
    let compiled = CompiledPolicy::compile(&context, &builtin_rules(), &[], &[]).unwrap();
    PolicyConfig {
        compiled: Arc::new(compiled),
        context,
        pre_approved: Vec::new(),
        builtins: true,
    }
}

#[tokio::test]
async fn test_c3_redaction_should_run_before_the_cut_and_its_note_should_stay() {
    let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
    let source = format!("token = {secret}\n{}", lines_of(40_000));
    for read_only in [true, false] {
        let provider = ToolScript::new(vec![vec![tool_call("c1", "leaky")]], None);
        let r = cap_rig_with(
            provider,
            vec![tool("leaky", read_only, text(&source))],
            Some(redacting_policy()),
            None,
        );
        let _ = r.turn("go").await;

        let content = r.tool_message("c1");

        assert!(
            !content.contains(secret),
            "read_only={read_only}: the secret was redacted"
        );
        assert!(
            content.contains("redacted 1 secret-shaped value(s)"),
            "read_only={read_only}: the redaction note stays"
        );
        assert!(
            content.contains("[hone: cut about "),
            "read_only={read_only}: and the result is cut"
        );
        assert!(
            estimate_text_tokens(&content) <= CAP,
            "read_only={read_only}: the whole message, note included, is within the cap: {}",
            estimate_text_tokens(&content)
        );
    }
}

// ---- C5 ------------------------------------------------------------------------------------

#[tokio::test]
async fn test_c5_the_receipt_should_count_the_cut_results_the_request_carries() {
    let big = lines_of(40_000);
    let small = lines_of(2_000);
    let provider = ToolScript::new(
        vec![vec![
            tool_call("b1", "big_one"),
            tool_call("b2", "big_two"),
            tool_call("s1", "small_one"),
        ]],
        None,
    );
    let r = cap_rig(
        provider,
        vec![
            tool("big_one", true, text(&big)),
            tool("big_two", true, text(&big)),
            tool("small_one", true, text(&small)),
        ],
    );

    let receipts = r.turn("go").await;

    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0]["tool_results_cut"], 0, "nothing carried yet");
    assert_eq!(
        receipts[1]["tool_results_cut"], 2,
        "two of the three results were cut"
    );
}
