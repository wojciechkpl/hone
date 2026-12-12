#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-C re-review (docs/plans/harness-p0-2026-12.md, C2/C3 as revised in 2bf90c8): JSON results
//! are shrunk recursively and stay valid JSON; the guard auto-read is cut once; `LoadHistory`
//! is JSON-aware. Cases ported from the reviewer's probe. Setup as in `p0c_tool_result_cap.rs`:
//! budget 64,000, share 0.25, cap 16,000 tokens, except the tiny-cap test.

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

fn parse(content: &str) -> Value {
    serde_json::from_str(content).unwrap_or_else(|e| {
        panic!(
            "valid JSON expected ({e}): {}",
            content.chars().take(200).collect::<String>()
        )
    })
}

fn one_tool(name: &'static str, out: Value) -> CapRig {
    let provider = ToolScript::new(vec![vec![tool_call("c1", name)]], None);
    cap_rig(provider, vec![tool(name, true, Out::Value(out))])
}

/// Every string in `v`, depth first.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

fn all_strings(v: &Value) -> Vec<String> {
    let mut out = vec![];
    strings(v, &mut out);
    out
}

/// A cut stream: it has a marker, keeps a head that starts the source and a tail that ends it,
/// and `N` is roughly the tokens it really lost.
fn check_stream(source: &str, shown: &str, what: &str) {
    let cut = split_at_marker(shown, "25").unwrap_or_else(|| panic!("{what} carries the marker"));
    assert!(
        !cut.head.is_empty() && source.starts_with(&cut.head),
        "{what} keeps its head"
    );
    let tail = cut.tail.trim_end_matches('\n');
    assert!(
        !tail.is_empty() && source.trim_end_matches('\n').ends_with(tail),
        "{what} keeps its tail"
    );
    let removed = estimate_text_tokens(source) as f64
        - estimate_text_tokens(&cut.head) as f64
        - estimate_text_tokens(&cut.tail) as f64;
    assert!(
        (cut.n as f64 - removed).abs() <= 0.25 * removed,
        "{what}: N = {} should be about the {removed} tokens removed",
        cut.n
    );
}

// ---- M1: two big streams in one shell result -------------------------------------------------

#[tokio::test]
async fn test_m1_a_shell_result_with_two_big_streams_should_cut_both_and_stay_valid_json() {
    for (a, b) in [(40_000u32, 40_000u32), (30_000, 17_000)] {
        let (out, err) = (lines_of(a), lines_of(b));
        let r = one_tool(
            "shell_like",
            json!({ "stdout": out, "stderr": err, "exit_code": 1 }),
        );
        let _ = r.turn("go").await;

        let content = r.tool_message("c1");

        let v = parse(&content);
        assert_eq!(v["exit_code"], 1, "stdout={a} stderr={b}");
        assert!(
            estimate_text_tokens(&content) <= CAP,
            "stdout={a} stderr={b}: within the cap: {}",
            estimate_text_tokens(&content)
        );
        check_stream(
            &out,
            v["stdout"].as_str().unwrap(),
            &format!("stdout of {a}/{b}"),
        );
        check_stream(
            &err,
            v["stderr"].as_str().unwrap(),
            &format!("stderr of {a}/{b}"),
        );
    }
}

// ---- M2: the guard read is cut once -----------------------------------------------------------

#[tokio::test]
async fn test_m2_a_40k_guard_read_should_be_cut_once_with_a_true_count_and_counted() {
    let read = json!({ "content": lines_of(40_000), "start_line": 1 });
    let read_tokens = estimate_text_tokens(&serde_json::to_string(&read).unwrap());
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
            tool("read_file", true, Out::Value(read)),
            tool("edit_file", false, Out::Value(json!({ "ok": true }))),
        ],
    );

    let receipts = r.turn("go").await;

    let content = r.tool_message("c1");
    assert!(
        content.contains("guard: auto-read 'src/x.rs' before edit"),
        "the guard ran"
    );
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
    assert_eq!(
        content.matches(MARKER_START).count(),
        1,
        "exactly one marker, for the read"
    );
    let n: u64 = content[content.find(MARKER_START).unwrap() + MARKER_START.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap();
    let marker_tokens = estimate_text_tokens(&format!(
        "{MARKER_START}{n}{}",
        MARKER_TAIL.replace("{P}", "25")
    ));
    let kept = estimate_text_tokens(&content) as i64 - marker_tokens as i64;
    let removed = read_tokens as i64 - kept;
    assert!(
        (n as i64 - removed).abs() as f64 <= 0.15 * removed as f64,
        "N = {n} should be within 15% of the {removed} tokens really removed"
    );
    assert_eq!(
        receipts.last().unwrap()["tool_results_cut"],
        1,
        "the cut read is counted"
    );
}

// ---- m1-m3: shapes ----------------------------------------------------------------------------

#[tokio::test]
async fn test_m1_nested_groups_should_keep_elements_from_the_first_and_last_groups() {
    let group = |g: usize| -> Value {
        Value::Array(
            (0..4_000)
                .map(|i| json!(format!("/work/project/src/g{g}/module_{i:05}/file.rs")))
                .collect(),
        )
    };
    let r = one_tool(
        "nested",
        json!({ "groups": [group(0), group(1), group(2), group(3)] }),
    );
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
    let seen = all_strings(&v);
    assert!(
        seen.contains(&"/work/project/src/g0/module_00000/file.rs".to_owned()),
        "the first element of the first group is kept"
    );
    assert!(
        seen.contains(&"/work/project/src/g3/module_03999/file.rs".to_owned()),
        "the last element of the last group is kept"
    );
    let paths = seen
        .iter()
        .filter(|s| s.starts_with("/work/project/"))
        .count();
    assert!(
        paths > 100,
        "real elements are kept, not just a marker: {paths}"
    );
}

#[tokio::test]
async fn test_m2_two_big_arrays_should_each_keep_elements() {
    let arr = |p: &str| -> Vec<Value> {
        (0..6_000)
            .map(|i| json!(format!("/work/{p}/module_{i:05}/file.rs")))
            .collect()
    };
    let (files, dirs) = (arr("f"), arr("d"));
    let r = one_tool("two", json!({ "files": files, "dirs": dirs }));
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
    for (key, source) in [("files", &files), ("dirs", &dirs)] {
        let kept = v[key]
            .as_array()
            .unwrap_or_else(|| panic!("{key} is still an array"));
        let real: Vec<&Value> = kept
            .iter()
            .filter(|e| !e.as_str().is_some_and(|s| s.starts_with(MARKER_START)))
            .collect();
        assert!(real.len() > 50, "{key} keeps elements: {}", real.len());
        assert_eq!(real[0], &source[0], "{key} keeps its first element");
        assert_eq!(
            *real.last().unwrap(),
            source.last().unwrap(),
            "{key} keeps its last element"
        );
    }
}

#[tokio::test]
async fn test_m3_forty_medium_fields_should_stay_valid_json_within_the_cap() {
    let mut wide = serde_json::Map::new();
    for k in 0..40 {
        wide.insert(format!("field_{k:02}"), json!(lines_of(1_000)));
    }
    let r = one_tool("wide", Value::Object(wide));
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    assert!(v.is_object());
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
}

// ---- m4: a cap below the marker ------------------------------------------------------------------

#[tokio::test]
async fn test_m4_a_cap_below_the_marker_should_stay_near_the_marker_size() {
    // Budget 0.008 x 128K = 1,024 tokens, share 0.05: a cap of 51 tokens, less than the marker
    // (about 70). Documents today's behaviour: the message is the marker with little else.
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
    sel.budget_ratio.value = Some(0.008);
    sel.tool_result_max_share.value = 0.05;
    let strategies = Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap(),
    );
    let provider = ToolScript::new(vec![vec![tool_call("c1", "par_tool")]], None);
    let r = cap_rig_with(
        provider,
        vec![tool("par_tool", true, Out::Value(json!(lines_of(5_000))))],
        None,
        Some(strategies),
    );
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    assert!(content.contains(MARKER_START), "cut: {content}");
    assert!(
        estimate_text_tokens(&content) <= 80,
        "about the marker's size: {}",
        estimate_text_tokens(&content)
    );
}

// ---- m5: LoadHistory is JSON-aware ---------------------------------------------------------------

#[tokio::test]
async fn test_m5_a_loaded_shell_result_should_stay_valid_json_after_the_cut() {
    let r = cap_rig(ToolScript::new(vec![], None), vec![]);
    let stdout = lines_of(40_000);
    let body = json!({ "stdout": stdout, "stderr": "", "exit_code": 0 }).to_string();
    let call = hone_proto::ToolCallRequest {
        id: "old1".to_owned(),
        name: "shell".to_owned(),
        arguments: json!({}),
    };
    let history = vec![
        Message::user("run it"),
        Message {
            role: hone_proto::Role::Assistant,
            content: hone_proto::Content::Text(String::new()),
            tool_calls: vec![call],
            tool_call_id: None,
        },
        Message::tool_result("old1".to_owned(), body),
    ];

    r.h.load_history(history).await;
    let loaded = r.h.get_messages().await;

    let m = loaded
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("old1"))
        .expect("kept");
    let content = m.content.as_text().to_string();
    let v = parse(&content);
    assert_eq!(v["exit_code"], 0);
    assert!(
        v["stdout"].as_str().unwrap().contains(MARKER_START),
        "stdout is cut"
    );
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
}

// ---- very wide objects: fields are dropped from the middle -----------------------------------

#[tokio::test]
async fn test_m3_a_very_wide_object_should_drop_middle_fields_and_keep_the_first_and_last() {
    // 500 fields of about 300 tokens: 150K tokens against a 16K cap, so each field's share
    // is smaller than a marker. Keys sort as written (field_000 .. field_499).
    let source: serde_json::Map<String, Value> = (0..500)
        .map(|k| (format!("field_{k:03}"), json!(lines_of(300))))
        .collect();
    let r = one_tool("very_wide", Value::Object(source.clone()));
    let _ = r.turn("go").await;

    let content = r.tool_message("c1");

    let v = parse(&content);
    let obj = v.as_object().expect("still an object");
    assert!(
        estimate_text_tokens(&content) <= CAP,
        "{}",
        estimate_text_tokens(&content)
    );
    assert_eq!(
        obj["field_000"], source["field_000"],
        "the first field is kept whole"
    );
    assert_eq!(
        obj["field_499"], source["field_499"],
        "the last field is kept whole"
    );
    let marker = obj
        .get("\u{2026}")
        .and_then(Value::as_str)
        .expect("a field with the key \"…\" holds the marker");
    assert!(marker.contains(MARKER_START), "{marker}");
    assert!(
        obj.len() < 500 && obj.len() > 10,
        "middle fields dropped, many kept: {}",
        obj.len()
    );
}
