#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C review round (docs/plans/harness-p0-2026-12.md, C2/C3/C5 as revised in d90fbf3):
//! arrays, a marker text inside a result, reused tool-call ids, a tiny cap, guard notes, and
//! `LoadHistory`. Same setup as `p0c_tool_result_cap.rs`: budget 64,000, share 0.25, cap 16,000
//! tokens, except the tiny-cap test (budget 2,048, share 0.05, cap 102).
//!
//! "Never over the cap" is checked strictly: `estimate_text_tokens(message content) <= cap`.

mod calibration_support;

use std::sync::Arc;

use calibration_support::*;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::estimate_text_tokens;
use hone_core::strategy::{StrategyDeps, StrategyRegistry};
use hone_proto::Message;
use serde_json::{Value, json};

const CAP: u32 = 16_000;
const MARKER_START: &str = "[hone: cut about ";

fn value(v: Value) -> Out {
    Out::Value(v)
}

fn parse(content: &str) -> Value {
    serde_json::from_str(content).unwrap_or_else(|e| {
        panic!(
            "valid JSON expected ({e}): {}",
            &content[..content.len().min(200)]
        )
    })
}

/// The array kept head and tail around its single marker element.
fn split_array<'a>(arr: &'a [Value], p: &str) -> (&'a [Value], &'a [Value]) {
    let at: Vec<usize> = arr
        .iter()
        .enumerate()
        .filter(|(_, e)| e.as_str().is_some_and(|s| s.starts_with(MARKER_START)))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        at.len(),
        1,
        "exactly one marker element: {at:?} of {}",
        arr.len()
    );
    let marker = arr[at[0]].as_str().unwrap();
    assert!(
        split_at_marker(marker, p).is_some(),
        "the marker element is the marker text: {marker}"
    );
    (&arr[..at[0]], &arr[at[0] + 1..])
}

fn tokens_of(items: &[Value]) -> f64 {
    estimate_text_tokens(&serde_json::to_string(items).unwrap()) as f64
}

fn check_array_cut(source: &[Value], kept: &[Value], content: &str) {
    let (head, tail) = split_array(kept, "25");
    assert!(source.starts_with(head), "head is the first elements");
    assert!(source.ends_with(tail), "tail is the last elements");
    let cap = CAP as f64;
    assert!(
        (0.55 * cap..=0.75 * cap).contains(&tokens_of(head)),
        "head ~70%: {}",
        tokens_of(head)
    );
    assert!(
        (0.20 * cap..=0.33 * cap).contains(&tokens_of(tail)),
        "tail ~30%: {}",
        tokens_of(tail)
    );
    assert!(
        estimate_text_tokens(content) <= CAP,
        "under the cap: {}",
        estimate_text_tokens(content)
    );
}

// ---- C2: arrays ----------------------------------------------------------------------------

#[tokio::test]
async fn test_c2_a_long_array_of_short_paths_should_lose_its_middle_elements() {
    let files: Vec<Value> = (0..10_000)
        .map(|i| json!(format!("/work/project/src/module_{i:05}/file.rs")))
        .collect();
    let provider = ToolScript::new(vec![vec![tool_call("c1", "glob_like")]], None);
    let r = cap_rig(
        provider,
        vec![tool(
            "glob_like",
            true,
            value(json!({ "files": files, "count": 10_000 })),
        )],
    );
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    assert_eq!(v["count"], 10_000, "the other keys are intact");
    check_array_cut(&files, v["files"].as_array().unwrap(), &content);
}

#[tokio::test]
async fn test_c2_a_grep_shaped_array_of_objects_should_lose_its_middle_elements() {
    let hits: Vec<Value> = (0..1_000)
        .map(|i| json!({ "file": format!("src/m{i}.rs"), "line": i, "content": format!("let value_{i} = compute({i}, \"alpha beta gamma\");") }))
        .collect();
    let provider = ToolScript::new(vec![vec![tool_call("c1", "grep_like")]], None);
    let r = cap_rig(
        provider,
        vec![tool("grep_like", true, value(json!({ "matches": hits })))],
    );
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    check_array_cut(&hits, v["matches"].as_array().unwrap(), &content);
}

// ---- C2: the cap decides, never the content -------------------------------------------------

fn marker_text() -> String {
    format!("[hone: cut about 123{}", MARKER_TAIL.replace("{P}", "25"))
}

#[tokio::test]
async fn test_c2_a_result_that_contains_the_marker_text_should_still_be_cut_when_over_the_cap() {
    let source = format!("{}\n{}", marker_text(), lines_of(40_000));
    let provider = ToolScript::new(vec![vec![tool_call("c1", "par_tool")]], None);
    let r = cap_rig(provider, vec![tool("par_tool", true, value(json!(source)))]);
    let _ = r.turn("go").await;

    let seen = visible(&r.tool_message("c1"));

    assert!(
        estimate_text_tokens(&seen) <= CAP,
        "cut to the cap: {}",
        estimate_text_tokens(&seen)
    );
    assert_eq!(
        seen.matches(MARKER_START).count(),
        2,
        "the file's own marker text in the kept head, and Hone's new marker"
    );
}

#[tokio::test]
async fn test_c5_a_result_with_the_marker_text_under_the_cap_should_not_count_as_cut() {
    let small = format!("{}\nsome notes\n", marker_text());
    let provider = ToolScript::new(vec![vec![tool_call("c1", "par_tool")]], None);
    let r = cap_rig(provider, vec![tool("par_tool", true, value(json!(small)))]);

    let receipts = r.turn("go").await;

    assert_eq!(receipts.len(), 2);
    assert_eq!(
        r.tool_message("c1"),
        serde_json::to_string(&json!(small)).unwrap(),
        "untouched"
    );
    assert_eq!(receipts[1]["tool_results_cut"], 0);
}

// ---- C5: counted per stored message ------------------------------------------------------------

#[tokio::test]
async fn test_c5_a_reused_tool_call_id_should_not_make_a_later_uncut_result_count() {
    let provider = ToolScript::new(
        vec![
            vec![tool_call("call_read_file", "big_one")],
            vec![tool_call("call_read_file", "small_one")],
        ],
        None,
    );
    let r = cap_rig(
        provider,
        vec![
            tool("big_one", true, value(json!(lines_of(40_000)))),
            tool("small_one", true, value(json!(lines_of(1_000)))),
        ],
    );

    let receipts = r.turn("go").await;

    assert_eq!(receipts.len(), 3);
    assert_eq!(receipts[0]["tool_results_cut"], 0);
    assert_eq!(
        receipts[1]["tool_results_cut"], 1,
        "the first result was cut"
    );
    assert_eq!(
        receipts[2]["tool_results_cut"], 1,
        "the second result, under the same id, was not"
    );
}

// ---- C2: room for the marker --------------------------------------------------------------------

#[tokio::test]
async fn test_c2_a_cut_result_should_never_go_over_a_tiny_cap() {
    // Budget 0.016 x 128K = 2,048 tokens, share 0.05: the cap is 102 tokens, barely more than
    // the marker. Room for the marker is reserved inside it.
    let mut sel = StrategySelection::from_sources(
        None,
        None,
        &|_: &str| None,
        &Flags {
            no_inject: true,
            ..Default::default()
        },
    )
    .unwrap();
    sel.budget_ratio.value = Some(0.016);
    sel.tool_result_max_share.value = 0.05;
    let strategies = Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap(),
    );
    for out in [
        value(json!(lines_of(5_000))),
        value(json!({ "stdout": lines_of(5_000), "exit_code": 1 })),
    ] {
        let provider = ToolScript::new(vec![vec![tool_call("c1", "par_tool")]], None);
        let r = cap_rig_with(
            provider,
            vec![tool("par_tool", true, out)],
            None,
            Some(strategies.clone()),
        );
        let _ = r.turn("go").await;

        let content = r.tool_message("c1");

        assert!(content.contains(MARKER_START), "cut: {content}");
        assert!(
            estimate_text_tokens(&content) <= 102,
            "a cut result is within the cap of 102 tokens: {}",
            estimate_text_tokens(&content)
        );
    }
}

// ---- C3: one tool message never goes over the cap ---------------------------------------------

#[tokio::test]
async fn test_c3_a_guard_auto_read_and_the_calls_own_result_together_should_stay_under_the_cap() {
    // Each is under the cap (14K tokens); the guard note + the edit's own result are 28K.
    let read = lines_of(14_000);
    let edit = lines_of(14_000);
    let provider = ToolScript::new(
        vec![vec![tool_call_args(
            "c1",
            "edit_file",
            json!({ "path": "src/x.rs" }),
        )]],
        None,
    );
    let r = cap_rig(
        provider,
        vec![
            tool("read_file", true, value(json!(read))),
            tool("edit_file", false, value(json!(edit))),
        ],
    );
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    assert!(
        content.contains("guard: auto-read 'src/x.rs' before edit"),
        "the guard ran"
    );
    assert!(content.contains(MARKER_START), "the combined text was cut");
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "one tool message stays under the cap: {}",
        estimate_text_tokens(&content)
    );
}

// ---- C3: LoadHistory ---------------------------------------------------------------------------

#[tokio::test]
async fn test_c3_an_oversized_tool_message_loaded_into_the_history_should_be_capped() {
    let provider = ToolScript::new(vec![], None);
    let r = cap_rig(provider, vec![]);
    let call = hone_proto::ToolCallRequest {
        id: "old1".to_owned(),
        name: "read_file".to_owned(),
        arguments: json!({}),
    };
    let small_call = hone_proto::ToolCallRequest {
        id: "old2".to_owned(),
        name: "read_file".to_owned(),
        arguments: json!({}),
    };
    let small = lines_of(2_000);
    let history = vec![
        Message::user("read two files"),
        Message {
            role: hone_proto::Role::Assistant,
            content: hone_proto::Content::Text(String::new()),
            tool_calls: vec![call, small_call],
            tool_call_id: None,
        },
        Message::tool_result("old1".to_owned(), lines_of(40_000)),
        Message::tool_result("old2".to_owned(), small.clone()),
    ];

    r.h.load_history(history).await;
    let loaded = r.h.get_messages().await;

    let big = loaded
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("old1"))
        .expect("old1 kept");
    let big = big.content.as_text().to_string();
    assert!(big.contains(MARKER_START), "cut as loaded");
    assert!(
        estimate_text_tokens(&big) <= CAP,
        "{}",
        estimate_text_tokens(&big)
    );
    let small_loaded = loaded
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("old2"))
        .expect("old2 kept");
    assert_eq!(
        small_loaded.content.as_text(),
        small,
        "a small one is untouched"
    );
}
