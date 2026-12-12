#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-B review round (docs/plans/harness-p0-2026-12.md, revised in 81da61b).
//!
//! - B1 estimator: one per-message estimate that counts tool-call names and arguments, used
//!   by both fitting and calibration. Tests 1-2 use a history whose assistant message has
//!   empty text and a large `write_file` argument.
//! - B7 usage convention, through the real `OpenAiProvider` against a tiny fake server
//!   (`calibration_support::start_server`) that counts requests itself (message text, tool-call
//!   names and arguments, tool definitions) and reports `prompt_tokens` with a warm cache.
//!   The expected ratios come from the server's count, never from Hone's own estimate.
//! - B1 schema branch + mid-turn learning (test 4).
//! - B3 fallbacks: the ratio used is the largest across the model and its fallbacks (test 5).
//!
//! Model `openai:custom-model` / `mock:test` are unknown: 64,000-token history budget.

mod calibration_support;

use calibration_support::*;

// ---- B1: tool-call arguments are counted by fitting --------------------------------------

fn history_with_a_big_write_file() -> Vec<hone_proto::Message> {
    let mut h = filler("a", 30_000);
    h.extend(write_file_call("wf1", 1_800));
    h.extend(filler("b", 31_000));
    h
}

#[tokio::test]
async fn test_b1_fitting_should_count_tool_call_arguments() {
    let h = history_with_a_big_write_file();
    let text_only = estimate(&h);
    let with_args = estimate_with_arguments(&h);
    assert!(
        text_only < 64_000,
        "fits when arguments are ignored: {text_only}"
    );
    assert!(
        with_args > 65_000,
        "does not fit when they count: {with_args}"
    );
    let r = spawn(Calib::constant(1.0));
    r.h.load_history(h).await;

    let _ = r.turn("go").await;

    let req = r.provider.last_request();
    let sent = estimate_with_arguments(
        &req.messages
            .iter()
            .filter(|m| !matches!(m.role, hone_proto::Role::System))
            .cloned()
            .collect::<Vec<_>>(),
    );
    assert!(
        sent <= 64_000,
        "request carries {sent} tokens counting arguments (> 64K)"
    );
    assert!(sent >= 30_000, "over-trimmed: {sent}");
}

#[tokio::test]
async fn test_b1_a_server_that_counts_arguments_should_not_push_the_ratio_to_two() {
    // Non-circular: the fake server counts the arguments out of the request JSON itself,
    // with factor 1.0 (a tokenizer that agrees with cl100k). Hone's estimate must count them
    // too, or it learns about 7K / 3K = 2.0 from a request that is not mis-tokenized at all.
    let r = server_rig(
        ServerCfg {
            factor: 1.0,
            cache_share: 0.0,
            tool_call_first: None,
        },
        0,
    )
    .await;
    let mut h = filler("a", 2_000);
    h.extend(write_file_call("wf1", 1_800));
    h.extend(filler("b", 1_000));
    r.h.load_history(h).await;

    let first = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(ratio(&first[0]), 1.0);
    assert_close(
        ratio(&second[0]),
        1.0,
        0.08,
        "the server agrees with cl100k",
    );
}

// ---- B7: one usage convention ------------------------------------------------------------

#[tokio::test]
async fn test_b7_a_warm_cache_should_not_inflate_the_learned_ratio() {
    // True ratio 1.3; 70% of the prompt is a cache hit. Counted twice that is 1.3 x 1.7 = 2.2
    // (clamped to 2.0).
    let r = server_rig(
        ServerCfg {
            factor: 1.3,
            cache_share: 0.7,
            tool_call_first: None,
        },
        0,
    )
    .await;
    r.fill_to("a", 3_000).await;

    let first = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(ratio(&first[0]), 1.0);
    assert_close(ratio(&second[0]), 1.3, 0.06, "learned ratio");
}

// ---- B1 schema branch + mid-turn learning -----------------------------------------------

#[tokio::test]
async fn test_b1_the_ratio_learned_after_call_one_should_be_used_by_call_two_of_the_same_turn() {
    // One tool whose definition is ~3000 tokens against ~1500 tokens of history: the server
    // counts the schema, so an estimate without it would learn 3x and clamp to 2.0. Half the
    // prompt is reported as cached (B7), so the usage convention matters here too.
    let r = server_rig(
        ServerCfg {
            factor: 1.5,
            cache_share: 0.5,
            tool_call_first: Some("probe"),
        },
        3_000,
    )
    .await;
    r.fill_to("a", 1_500).await;

    let receipts = r.turn("use the probe").await;

    assert_eq!(receipts.len(), 2, "call 1 (tool call) and call 2 (answer)");
    assert_eq!(ratio(&receipts[0]), 1.0);
    assert_close(ratio(&receipts[1]), 1.5, 0.1, "call 2 of the same turn");
}

#[tokio::test]
async fn test_b3_call_two_of_the_same_turn_should_be_fitted_with_the_ratio_learned_in_call_one() {
    // 50K of history: sent whole on call 1 (ratio 1.0); on call 2 the budget is 64K / 1.5.
    let r = server_rig(
        ServerCfg {
            factor: 1.5,
            cache_share: 0.5,
            tool_call_first: Some("probe"),
        },
        3_000,
    )
    .await;
    r.fill_to("a", 50_000).await;

    let _ = r.turn("use the probe").await;

    let call1 = r.history_tokens_of_request(0);
    let call2 = r.history_tokens_of_request(1);
    assert!(call1 >= 49_000, "call 1 is sent whole: {call1}");
    assert!(call2 <= 44_000, "call 2 fitted to 64K/1.5 = 42.7K: {call2}");
    assert!(
        call2 >= 38_000,
        "over-trimmed (a ratio clamped to 2.0 gives 32K): {call2}"
    );
}

// ---- B3: the largest ratio across the model and its fallbacks ------------------------------

fn fallback_script() -> Script {
    Box::new(|i, _| {
        if i == 0 {
            Report::FallbackRatio {
                fallback: "mock:fb",
                ratio: 1.6,
            }
        } else {
            Report::Ratio(1.0)
        }
    })
}

#[tokio::test]
async fn test_b3_the_ratio_used_should_be_the_largest_across_the_model_and_its_fallbacks() {
    let r = spawn(Calib::with_fallbacks(fallback_script(), vec!["mock:fb"]));
    r.fill_to("a", 3_000).await;

    let first = r.turn("one").await;
    let second = r.turn("two").await;

    assert_eq!(first[0]["model"], "mock:test");
    assert_eq!(ratio(&first[0]), 1.0, "nothing learned yet");
    assert_eq!(second[0]["model"], "mock:test");
    assert_close(ratio(&second[0]), 1.6, 0.04, "primary 1.0, fallback 1.6");
}

#[tokio::test]
async fn test_b3_fitting_should_use_the_fallbacks_ratio_for_a_request_to_the_primary() {
    let r = spawn(Calib::with_fallbacks(fallback_script(), vec!["mock:fb"]));
    r.fill_to("a", 3_000).await;
    let _ = r.turn("one").await;
    r.fill_to("b", 50_000).await;

    let _ = r.turn("two").await;

    let sent = r.sent_history_tokens();
    assert!(sent <= 41_000, "fitted to 64K/1.6 = 40K, sent {sent}");
    assert!(sent >= 25_000, "over-trimmed: {sent}");
}

// ---- B8: receipts count like fitting -----------------------------------------------------

fn history_block_tokens(receipt: &serde_json::Value) -> i64 {
    receipt["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["slot"] == "history")
        .expect("a history block")["tokens"]
        .as_i64()
        .unwrap()
}

/// The non-system messages of the request the provider got, counted with the estimator that
/// includes tool-call names and arguments (the framing differs by a few tokens per call).
fn sent_tokens_with_arguments(r: &Rig) -> i64 {
    let msgs: Vec<_> = r
        .provider
        .last_request()
        .messages
        .into_iter()
        .filter(|m| !matches!(m.role, hone_proto::Role::System))
        .collect();
    estimate_with_arguments(&msgs) as i64
}

#[tokio::test]
async fn test_b8_the_receipts_history_block_should_count_tool_call_arguments_like_fitting() {
    let mut h = filler("a", 2_000);
    h.extend(write_file_call("wf1", 1_800));
    h.extend(filler("b", 1_000));
    let r = spawn(Calib::constant(1.0));
    r.h.load_history(h).await;

    let receipts = r.turn("go").await;

    let counted = history_block_tokens(&receipts[0]);
    let want = sent_tokens_with_arguments(&r);
    assert!(
        want > 6_000,
        "precondition: the arguments are in the request: {want}"
    );
    assert!(
        (counted - want).abs() <= 40,
        "history block {counted} tokens, the request is {want} counting arguments"
    );

    // Guard: a history without tool calls keeps today's numbers (exactly the plain count).
    let plain = spawn(Calib::constant(1.0));
    plain.fill_to("a", 3_000).await;
    let receipts = plain.turn("go").await;
    let msgs: Vec<_> = plain
        .provider
        .last_request()
        .messages
        .into_iter()
        .filter(|m| !matches!(m.role, hone_proto::Role::System))
        .collect();
    assert_eq!(history_block_tokens(&receipts[0]), estimate(&msgs) as i64);
}
