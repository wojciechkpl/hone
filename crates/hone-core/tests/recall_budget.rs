#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! K1-K8 of `docs/plans/recall-token-budget-2026-12.md`: `[memory] max_tokens` caps the
//! recalled-memory block of the system prompt, through a real `Agent` and a scripted provider.
//!
//! - K1: the built-in recall strategy's params carry `"max_tokens"` (default 2000 for an agent
//!   built without `with_strategies`; the selection's value otherwise; semantic fusion adds
//!   `rrf_k` and `semantic_fetch` as before).
//! - K2: block format unchanged; `estimate_text_tokens(block) <= max_tokens` always.
//! - K3: memories go in rank order, each whole while the whole block still fits.
//! - K4: the first memory that does not fit is cut (>= 100 tokens left) to the longest prefix
//!   that fits plus the marker, using the space (`>= max_tokens - 16`), or left out (< 100
//!   left); every later memory is left out either way.
//! - K5: the best-ranked memory always appears (whole or cut), even at the 200-token floor.
//! - K6: receipt sources and the `MemoryRecalled` event list only the memories sent; the
//!   left-out ones are in the receipt's top-level `dropped`.
//! - K7: the "model-written" untrusted label counts only memories actually sent (observed
//!   through the forced-approval rule: with no approver, `memory_write` after untrusted
//!   context is a tool error).
//! - K8: the budget applies to a registered (custom) recaller too. Most tests here use one
//!   because it returns memories in an order the test controls.
//!
//! Assumption: the recall block is the part of a system message that starts at
//! `"\n\n## Relevant context from memory:\n"` and runs to the end of that message or to the
//! next `"\n\n## "` section.

mod receipts_support;

use std::sync::Arc;

use async_trait::async_trait;
use hone_config::resolve::ConfigLayer;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::estimate_text_tokens;
use hone_core::strategy::{
    Origin, RecallQuery, Recaller, ResolvedStrategies, StrategyDeps, StrategyRegistry,
};
use hone_core::{Agent, Skill, SkillRegistry};
use hone_memory::{
    EmbedError, Embedder, Embedding, InMemoryStore, Memory, MemoryError, MemoryKind, MemoryStore,
    ScoredMemory,
};
use hone_proto::{AgentEvent, ContextReceipt, Slot, SourceRef, StrategyId, sha256_hex};
use receipts_support::*;
use serde_json::json;

const HEADER: &str = "\n\n## Relevant context from memory:\n";
const MARKER: &str = " [\u{2026} cut to fit memory.max_tokens]";

fn no_env(_: &str) -> Option<String> {
    None
}

fn user_layer(raw: &str) -> ConfigLayer {
    ConfigLayer::from_toml("/home/u/.config/hone/config.toml", raw).unwrap()
}

fn mem(id: &str, content: &str, tags: &[&str]) -> Memory {
    Memory {
        id: id.to_owned(),
        content: content.to_owned(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        weight: 1.0,
        created_at: 1_000_000,
        decay_at: None,
        kind: MemoryKind::Feedback,
        description: None,
        embedding: None,
    }
}

/// Text of about `tokens` tokens (never fewer): numbered words, so a prefix is checkable.
fn filler(tag: &str, tokens: u32) -> String {
    let mut s = String::new();
    let mut i = 0;
    while estimate_text_tokens(&s) < tokens {
        s.push_str(&format!("{tag}-w{i:05} "));
        i += 1;
    }
    s.trim_end().to_owned()
}

/// Recalls a fixed list, in this order, whatever the query.
struct Ordered {
    id: StrategyId,
    memories: Vec<Memory>,
}

#[async_trait]
impl Recaller for Ordered {
    fn id(&self) -> &StrategyId {
        &self.id
    }
    async fn recall(
        &self,
        _store: &dyn MemoryStore,
        _q: &RecallQuery<'_>,
    ) -> Result<Vec<ScoredMemory>, MemoryError> {
        Ok(self
            .memories
            .iter()
            .cloned()
            .map(|memory| ScoredMemory { memory, score: 1.0 })
            .collect())
    }
}

/// A selection with `[memory] max_tokens = max` (when given) and the `ordered` recaller.
fn ordered_strategies(memories: Vec<Memory>, max: Option<u32>) -> Arc<ResolvedStrategies> {
    let mut reg = StrategyRegistry::with_builtins();
    reg.register_recaller(
        "ordered",
        Origin::Plugin("test".to_owned()),
        Arc::new(move |_params, _deps| {
            Ok(Arc::new(Ordered {
                id: StrategyId {
                    slot: Slot::Recall,
                    name: "ordered".to_owned(),
                    version: "1.0".to_owned(),
                    params_sha256: sha256_hex(b"{}"),
                },
                memories: memories.clone(),
            }) as Arc<dyn Recaller>)
        }),
    );
    let toml = match max {
        Some(m) => format!("[memory]\nmax_tokens = {m}\ntop_k = 20\nwriter = \"tool\"\n"),
        None => "[memory]\ntop_k = 20\nwriter = \"tool\"\n".to_owned(),
    };
    let u = user_layer(&toml);
    let mut sel = StrategySelection::from_sources(
        Some(&u),
        None,
        &no_env,
        &Flags {
            no_inject: true,
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    sel.recaller.value = "ordered".to_owned();
    Arc::new(
        reg.build(&sel, &StrategyDeps::default())
            .unwrap_or_else(|e| panic!("build failed: {e}")),
    )
}

fn builtin_strategies(toml: &str) -> Arc<ResolvedStrategies> {
    let u = user_layer(toml);
    let sel = StrategySelection::from_sources(
        Some(&u),
        None,
        &no_env,
        &Flags {
            no_inject: true,
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Arc::new(
        StrategyRegistry::with_builtins()
            .build(&sel, &StrategyDeps::default())
            .unwrap_or_else(|e| panic!("build failed: {e}")),
    )
}

struct Run {
    block: String,
    events: Vec<AgentEvent>,
    receipt: ContextReceipt,
}

fn receipts(events: &[AgentEvent]) -> Vec<ContextReceipt> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ContextAssembled { receipt } => Some(receipt.clone()),
            _ => None,
        })
        .collect()
}

/// The recall block of the first request, or "" when there is none.
fn recall_block(r: &Rig) -> String {
    for m in &r.provider.request(0).messages {
        let text = m.content.as_text();
        if let Some(start) = text.find(HEADER) {
            let tail = &text[start..];
            let end = tail[2..].find("\n\n## ").map_or(tail.len(), |i| i + 2);
            return tail[..end].to_owned();
        }
    }
    String::new()
}

async fn run_with(strategies: Option<Arc<ResolvedStrategies>>, memories_in_store: Vec<Memory>) -> Run {
    let store = Arc::new(InMemoryStore::new());
    for m in memories_in_store {
        store.record(m).await.unwrap();
    }
    let mut r = rig(
        vec![],
        Opts {
            memory: Some(store),
            ..Default::default()
        },
    );
    if let Some(s) = strategies {
        r.agent = std::mem::replace(
            &mut r.agent,
            Agent::new(config(r.provider.clone(), Opts::default())),
        )
        .with_strategies(s);
    }
    let events = r.turn("rebase the zorblax branch").await;
    let receipt = receipts(&events).remove(0);
    Run {
        block: recall_block(&r),
        events,
        receipt,
    }
}

/// A run with the `ordered` recaller returning `memories` and the given budget.
async fn ordered_run(memories: Vec<Memory>, max: Option<u32>) -> Run {
    run_with(Some(ordered_strategies(memories, max)), vec![]).await
}

fn line(m: &Memory) -> String {
    format!("- {}\n", m.content)
}

fn recalled_snippets(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::MemoryRecalled { entries } => {
                Some(entries.iter().map(|(_, s)| s.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .next()
        .unwrap_or_default()
}

fn ids_of(sources: impl Iterator<Item = SourceRef>) -> Vec<String> {
    sources
        .filter_map(|s| match s {
            SourceRef::Memory { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

fn recall_ids(r: &ContextReceipt) -> Vec<String> {
    let b = r
        .blocks
        .iter()
        .find(|b| b.slot == Slot::Recall)
        .expect("a Recall block");
    ids_of(b.sources.iter().map(|s| s.source.clone()))
}

fn dropped_ids(r: &ContextReceipt) -> Vec<String> {
    ids_of(r.dropped.iter().cloned())
}

// ---- K2 / K3: format, order, whole while it fits -----------------------------------------

#[tokio::test]
async fn test_k2_k3_memories_that_all_fit_should_be_sent_whole_in_rank_order_in_the_unchanged_format() {
    let ms = vec![
        mem("a", "ALPHA small note", &[]),
        mem("b", "BRAVO small note", &["source:tool"]),
        mem("c", "CHARLIE small note", &[]),
    ];
    let run = ordered_run(ms.clone(), Some(2000)).await;

    let expected = format!(
        "{HEADER}- ALPHA small note\n- (model-written) BRAVO small note\n- CHARLIE small note\n"
    );
    assert_eq!(run.block, expected);
    assert!(run.receipt.dropped.is_empty(), "{:?}", run.receipt.dropped);
}

#[tokio::test]
async fn test_k2_k3_the_block_should_never_exceed_max_tokens_and_fill_in_whole_memories_first() {
    let a = mem("a", &filler("A", 300), &[]);
    let b = mem("b", &filler("B", 300), &[]);
    let c = mem("c", &filler("C", 300), &[]);
    let run = ordered_run(vec![a.clone(), b.clone(), c.clone()], Some(900)).await;

    assert!(run.block.starts_with(HEADER));
    assert!(run.block.contains(&line(&a)), "A whole");
    assert!(run.block.contains(&line(&b)), "B whole");
    assert!(
        run.block.find(&line(&a)).unwrap() < run.block.find(&line(&b)).unwrap(),
        "rank order"
    );
    assert!(estimate_text_tokens(&run.block) <= 900, "{}", estimate_text_tokens(&run.block));
}

#[tokio::test]
async fn test_k2_a_default_agent_should_cap_a_builtin_recall_at_2000_tokens() {
    // Built-in bm25 recall, no `with_strategies`: five big memories matching the query.
    let memories: Vec<Memory> = (0..5)
        .map(|i| {
            mem(
                &format!("m{i}"),
                &format!("zorblax branch rebase notes {}", filler(&format!("M{i}"), 3000)),
                &[],
            )
        })
        .collect();
    let run = run_with(None, memories).await;

    let tokens = estimate_text_tokens(&run.block);
    assert!(run.block.starts_with(HEADER), "a block was sent");
    assert!(tokens <= 2000, "default cap is 2000, got {tokens}");
    assert!(tokens >= 2000 - 16, "the first memory is cut to the space: {tokens}");
    assert!(run.block.contains(MARKER), "cut and marked");
}

#[tokio::test]
async fn test_k2_a_selection_value_should_cap_a_builtin_recall() {
    let memories: Vec<Memory> = (0..3)
        .map(|i| {
            mem(
                &format!("m{i}"),
                &format!("zorblax branch rebase notes {}", filler(&format!("M{i}"), 3000)),
                &[],
            )
        })
        .collect();
    let s = builtin_strategies("[memory]\nmax_tokens = 700\n");
    let run = run_with(Some(s), memories).await;

    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= 700 && tokens >= 700 - 16, "{tokens}");
}

// ---- K4: the first memory that does not fit ------------------------------------------------

#[tokio::test]
async fn test_k4_the_first_memory_that_does_not_fit_should_be_cut_to_the_space_left_and_the_rest_dropped() {
    let max = 1000;
    let a = mem("a", &filler("A", 200), &[]);
    let b = mem("b", &filler("B", 6000), &[]);
    let c = mem("c", "C-TINY", &[]);
    let d = mem("d", "D-TINY", &[]);
    let run = ordered_run(vec![a.clone(), b.clone(), c, d], Some(max)).await;

    // A whole, then B cut, then nothing.
    let head = format!("{HEADER}{}", line(&a));
    assert!(run.block.starts_with(&head), "A whole first");
    let rest = &run.block[head.len()..];
    let cut_line = rest
        .strip_prefix("- ")
        .and_then(|r| r.strip_suffix(&format!("{MARKER}\n")))
        .unwrap_or_else(|| panic!("the rest is one cut memory ending in the marker: {rest:?}"));
    assert!(!cut_line.is_empty());
    assert!(b.content.starts_with(cut_line), "the cut text is a prefix of the content");
    assert!(cut_line.len() < b.content.len(), "actually cut");
    assert!(!run.block.contains("C-TINY") && !run.block.contains("D-TINY"), "later memories are left out");

    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= max, "fits: {tokens}");
    assert!(tokens >= max - 16, "uses the space: {tokens}");
}

#[tokio::test]
async fn test_k4_a_cut_should_be_on_a_char_boundary_for_multibyte_content() {
    // Every char is 3 bytes in UTF-8; a byte-index cut would panic or split a char.
    let big: String = "\u{65e5}\u{672c}\u{8a9e}".repeat(6000);
    let b = mem("b", &big, &[]);
    let run = ordered_run(vec![b.clone()], Some(500)).await;

    let body = run
        .block
        .strip_prefix(&format!("{HEADER}- "))
        .and_then(|r| r.strip_suffix(&format!("{MARKER}\n")))
        .unwrap_or_else(|| panic!("one cut memory: {:?}", run.block.chars().take(80).collect::<String>()));
    assert!(big.starts_with(body));
    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= 500 && tokens >= 500 - 16, "{tokens}");
}

#[tokio::test]
async fn test_k4_with_less_than_100_tokens_left_the_memory_should_be_left_out_not_cut() {
    let max = 500;
    // Grow A until the block so far leaves fewer than 100 tokens (but A still fits whole).
    let mut words = 1;
    let a = loop {
        let candidate = mem("a", &filler("A", words), &[]);
        let so_far = estimate_text_tokens(&format!("{HEADER}{}", line(&candidate)));
        if so_far > max - 90 {
            break candidate;
        }
        words += 4;
    };
    let so_far = estimate_text_tokens(&format!("{HEADER}{}", line(&a)));
    assert!(so_far <= max && max - so_far < 100, "harness: {so_far} used of {max}");
    let b = mem("b", &filler("B", 5000), &[]);
    let c = mem("c", "C-TINY", &[]);
    let run = ordered_run(vec![a.clone(), b, c], Some(max)).await;

    assert_eq!(run.block, format!("{HEADER}{}", line(&a)), "A only: no cut B, no later C");
    assert!(!run.block.contains(MARKER));
    assert_eq!(dropped_ids(&run.receipt), ["b", "c"]);
}

#[tokio::test]
async fn test_k4_with_100_or_more_tokens_left_the_memory_should_be_cut() {
    let max = 600;
    let a = mem("a", &filler("A", 300), &[]);
    let used = estimate_text_tokens(&format!("{HEADER}{}", line(&a)));
    assert!(max - used >= 100, "harness: {used} used");
    let b = mem("b", &filler("B", 5000), &[]);
    let run = ordered_run(vec![a, b], Some(max)).await;

    assert!(run.block.contains(MARKER), "cut with 100+ left");
    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= max && tokens >= max - 16, "{tokens}");
}

#[tokio::test]
async fn test_k4_a_memory_that_just_fits_whole_should_not_be_marked_cut_and_the_next_one_is_tried() {
    let max = 1200;
    let a = mem("a", &filler("A", 200), &[]);
    let b = mem("b", &filler("B", 200), &[]);
    let c = mem("c", &filler("C", 200), &[]);
    let run = ordered_run(vec![a.clone(), b.clone(), c.clone()], Some(max)).await;

    assert_eq!(run.block, format!("{HEADER}{}{}{}", line(&a), line(&b), line(&c)));
    assert!(!run.block.contains(MARKER));
}

// ---- K5: the best memory always appears --------------------------------------------------------

#[tokio::test]
async fn test_k5_the_best_memory_should_appear_cut_even_at_the_200_token_floor() {
    let b = mem("best", &filler("BEST", 15_000), &[]);
    let c = mem("next", "NEXT-TINY", &[]);
    let run = ordered_run(vec![b.clone(), c], Some(200)).await;

    let body = run
        .block
        .strip_prefix(&format!("{HEADER}- "))
        .and_then(|r| r.strip_suffix(&format!("{MARKER}\n")))
        .unwrap_or_else(|| panic!("the best memory, cut: {:?}", run.block.chars().take(80).collect::<String>()));
    assert!(b.content.starts_with(body) && body.len() > 100);
    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= 200 && tokens >= 200 - 16, "{tokens}");
    assert_eq!(recall_ids(&run.receipt), ["best"]);
}

#[tokio::test]
async fn test_k5_a_best_memory_that_fits_whole_should_be_whole() {
    let b = mem("best", "SMALL BEST NOTE", &[]);
    let run = ordered_run(vec![b.clone()], Some(200)).await;
    assert_eq!(run.block, format!("{HEADER}{}", line(&b)));
}

// ---- K6: receipt and event list only what was sent -----------------------------------------

#[tokio::test]
async fn test_k6_receipt_and_event_should_list_the_kept_memories_cut_one_included_in_prompt_order() {
    let a = mem("a", &format!("ALPHA-NOTE {}", filler("A", 200)), &[]);
    let b = mem("b", &format!("BRAVO-NOTE {}", filler("B", 6000)), &[]);
    let c = mem("c", "CHARLIE-NOTE", &[]);
    let d = mem("d", "DELTA-NOTE", &[]);
    let run = ordered_run(vec![a, b, c, d], Some(1000)).await;

    assert_eq!(recall_ids(&run.receipt), ["a", "b"], "sent: A whole and B cut, in prompt order");
    let snippets = recalled_snippets(&run.events);
    assert_eq!(snippets.len(), 2, "{snippets:?}");
    assert!(snippets[0].starts_with("ALPHA-NOTE") && snippets[1].starts_with("BRAVO-NOTE"), "{snippets:?}");
    assert_eq!(dropped_ids(&run.receipt), ["c", "d"], "left out, in rank order");
}

#[tokio::test]
async fn test_k6_dropped_should_hold_a_memory_left_out_for_lack_of_space_as_a_memory_source() {
    let max = 500;
    let mut words = 1;
    let a = loop {
        let candidate = mem("a", &filler("A", words), &[]);
        if estimate_text_tokens(&format!("{HEADER}{}", line(&candidate))) > max - 90 {
            break candidate;
        }
        words += 4;
    };
    let run = ordered_run(vec![a, mem("b", &filler("B", 3000), &[])], Some(max)).await;

    assert_eq!(recall_ids(&run.receipt), ["a"]);
    assert!(
        run.receipt
            .dropped
            .iter()
            .any(|s| matches!(s, SourceRef::Memory { id, .. } if id == "b")),
        "{:?}",
        run.receipt.dropped
    );
}

#[tokio::test]
async fn test_k6_a_run_with_no_budget_pressure_should_drop_nothing() {
    let run = ordered_run(vec![mem("a", "ALPHA", &[]), mem("b", "BRAVO", &[])], Some(2000)).await;
    assert_eq!(recall_ids(&run.receipt), ["a", "b"]);
    assert!(run.receipt.dropped.is_empty());
    assert_eq!(recalled_snippets(&run.events), ["ALPHA", "BRAVO"]);
}

#[tokio::test]
async fn test_k6_the_budget_should_keep_builtin_candidate_cuts_and_budget_drops_apart_without_overlap() {
    // Built-in recall with an embedder: the existing "cut candidates" stay, and nothing is
    // both sent and dropped.
    let mut memories = Vec::new();
    for i in 0..4 {
        memories.push(Memory {
            embedding: Some(vec![1.0 - i as f32 * 0.05, 0.1 * i as f32]),
            ..mem(
                &format!("f{i}"),
                &format!("zorblax rebase {}", filler(&format!("F{i}"), 1500)),
                &[],
            )
        });
    }
    let store = Arc::new(InMemoryStore::new());
    for m in memories {
        store.record(m).await.unwrap();
    }
    struct Fixed;
    #[async_trait]
    impl Embedder for Fixed {
        fn dim(&self) -> usize {
            2
        }
        async fn embed(&self, _t: &str) -> Result<Embedding, EmbedError> {
            Ok(vec![1.0, 0.0])
        }
    }
    let mut r = rig(
        vec![],
        Opts {
            memory: Some(store),
            embedder: Some(Arc::new(Fixed)),
            ..Default::default()
        },
    );
    let events = r.turn("rebase the zorblax branch").await;
    let rc = receipts(&events).remove(0);

    let sent = recall_ids(&rc);
    assert!(!sent.is_empty());
    let dropped = dropped_ids(&rc);
    assert!(sent.iter().all(|id| !dropped.contains(id)), "{sent:?} vs {dropped:?}");
    assert_eq!(sent.len() + dropped.len(), 4, "every candidate is sent or dropped: {sent:?} {dropped:?}");
    assert!(estimate_text_tokens(&recall_block(&r)) <= 2000);
}

// ---- K7: the untrusted label counts only memories sent ----------------------------------------

/// Run a turn whose only model action is a `memory_write`; return whether it was refused.
/// No approver exists, so a write made with untrusted content in context is a tool error.
async fn write_is_refused(memories: Vec<Memory>, max: u32) -> bool {
    let store = Arc::new(InMemoryStore::new());
    let mut r = rig(
        vec![vec![call(
            "w1",
            "memory_write",
            json!({ "kind": "reference", "content": "Latency dashboards live in Grafana under the platform folder." }),
        )]],
        Opts {
            memory: Some(store),
            ..Default::default()
        },
    );
    r.agent = std::mem::replace(
        &mut r.agent,
        Agent::new(config(r.provider.clone(), Opts::default())),
    )
    .with_strategies(ordered_strategies(memories, Some(max)));
    let events = r.turn("rebase the zorblax branch").await;
    events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolCallEnd { id, is_error, .. } if id == "w1" => Some(*is_error),
            _ => None,
        })
        .expect("a ToolCallEnd for the memory_write")
}

#[tokio::test]
async fn test_k7_a_model_written_memory_that_was_sent_should_make_the_context_untrusted() {
    let user = mem("u", &filler("U", 150), &[]);
    let model = mem("m", "MODEL-WRITTEN note", &["source:tool"]);
    assert!(
        write_is_refused(vec![user, model], 1000).await,
        "the model-written memory is in the prompt: a write without an approver is refused"
    );
}

#[tokio::test]
async fn test_k7_a_model_written_memory_that_was_left_out_should_not_make_the_context_untrusted() {
    let big_user = mem("u", &filler("U", 6000), &[]);
    let model = mem("m", "MODEL-WRITTEN note", &["source:tool"]);
    assert!(
        !write_is_refused(vec![big_user, model], 400).await,
        "the model-written memory was budget-dropped: nothing untrusted was sent"
    );
}

#[tokio::test]
async fn test_k7_a_cut_model_written_memory_should_still_make_the_context_untrusted() {
    let model = mem("m", &filler("M", 6000), &["source:tool"]);
    assert!(write_is_refused(vec![model], 400).await, "a cut memory was sent");
}

// ---- K8: registered recallers ----------------------------------------------------------------------

#[tokio::test]
async fn test_k8_a_registered_recaller_should_be_capped_by_the_budget() {
    let ms: Vec<Memory> = (0..5)
        .map(|i| mem(&format!("m{i}"), &filler(&format!("R{i}"), 4000), &[]))
        .collect();
    let run = ordered_run(ms, None).await; // default 2000

    let tokens = estimate_text_tokens(&run.block);
    assert!(tokens <= 2000 && tokens >= 2000 - 16, "{tokens}");
    assert_eq!(recall_ids(&run.receipt), ["m0"]);
    assert_eq!(dropped_ids(&run.receipt), ["m1", "m2", "m3", "m4"]);
}

// ---- K1: the receipt's recall params -----------------------------------------------------------------

fn recall_params_hash(r: &ContextReceipt) -> (String, String) {
    let b = r.blocks.iter().find(|b| b.slot == Slot::Recall).expect("a Recall block");
    (b.strategy.name.clone(), b.strategy.params_sha256.clone())
}

fn small_store_memories() -> Vec<Memory> {
    vec![mem("m-a", "NOTE-A about rebasing the zorblax branch", &[])]
}

#[tokio::test]
async fn test_k1_an_agent_without_strategies_should_hash_params_with_max_tokens_2000() {
    let run = run_with(None, small_store_memories()).await;
    assert_eq!(
        recall_params_hash(&run.receipt),
        (
            "bm25".to_owned(),
            sha256_hex(br#"{"exclude":["outcome"],"limit":5,"max_tokens":2000}"#)
        )
    );
}

#[tokio::test]
async fn test_k1_the_default_selection_should_hash_the_same_params() {
    let run = run_with(Some(builtin_strategies("")), small_store_memories()).await;
    assert_eq!(
        recall_params_hash(&run.receipt).1,
        sha256_hex(br#"{"exclude":["outcome"],"limit":5,"max_tokens":2000}"#)
    );
}

#[tokio::test]
async fn test_k1_a_configured_max_tokens_should_change_the_params_hash() {
    let run = run_with(
        Some(builtin_strategies("[memory]\nmax_tokens = 1500\ntop_k = 4\n")),
        small_store_memories(),
    )
    .await;
    assert_eq!(
        recall_params_hash(&run.receipt).1,
        sha256_hex(br#"{"exclude":["outcome"],"limit":4,"max_tokens":1500}"#)
    );
}

#[tokio::test]
async fn test_k1_semantic_fusion_should_add_rrf_k_and_semantic_fetch_after_max_tokens() {
    struct Fixed;
    #[async_trait]
    impl Embedder for Fixed {
        fn dim(&self) -> usize {
            2
        }
        async fn embed(&self, _t: &str) -> Result<Embedding, EmbedError> {
            Ok(vec![1.0, 0.0])
        }
    }
    let store = Arc::new(InMemoryStore::new());
    store
        .record(Memory {
            embedding: Some(vec![1.0, 0.0]),
            ..mem("e1", "an embedded note", &[])
        })
        .await
        .unwrap();
    let mut r = rig(
        vec![],
        Opts {
            memory: Some(store),
            embedder: Some(Arc::new(Fixed)),
            ..Default::default()
        },
    );
    let events = r.turn("quokka wrangling").await;
    let rc = receipts(&events).remove(0);
    assert_eq!(
        recall_params_hash(&rc),
        (
            "bm25+semantic:rrf".to_owned(),
            sha256_hex(br#"{"exclude":["outcome"],"limit":5,"max_tokens":2000,"rrf_k":60,"semantic_fetch":20}"#)
        )
    );
}

// Keeps the imports used when a section above changes.
#[allow(dead_code)]
fn _unused(_: Skill, _: SkillRegistry) {}
