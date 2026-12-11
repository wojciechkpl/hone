#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! P0-A of `docs/plans/harness-p0-2026-12.md`: receipts name things correctly.
//!
//! - A1 (spec row S21): all four memory writers (`triggers`, `tool`,
//!   `triggers+tool`, `off`) build their `StrategyId` with `Slot::MemoryWriter`.
//!   Observed through `StrategyRegistry::with_builtins().build(..).writer_id()`.
//! - A2: the `SystemPrompt` block of a `ContextReceipt` has params
//!   `{"text_sha256": "<lowercase hex sha256 of the system message text>"}`,
//!   so `params_sha256 == sha256_hex(<that JSON, serde_json compact form>)`.
//!   Assumption: the params JSON is hashed in serde_json's compact form with
//!   the single key `text_sha256` (same as the other blocks' params hashes).
//!   (The null form for a request with no system message is not reachable
//!   through `Agent`, which always sends one; it is not tested here.)
//!   Name, slot, tokens and position stay as before.

mod receipts_support;

use hone_config::resolve::ConfigLayer;
use hone_config::strategy::{Flags, StrategySelection};
use hone_core::strategy::{StrategyDeps, StrategyRegistry};
use hone_core::{Agent, estimate_text_tokens};
use hone_proto::{AgentEvent, ContextReceipt, Slot, sha256_hex};
use receipts_support::*;

const USER: &str = "/home/u/.config/hone/config.toml";

fn writer_slot(name: &str) -> (Slot, String) {
    let toml = format!("[memory]\nwriter = \"{name}\"\n");
    let u = ConfigLayer::from_toml(USER, &toml).unwrap();
    let flags = Flags {
        no_inject: true,
        ..Default::default()
    };
    let sel = StrategySelection::from_sources(Some(&u), None, &|_| None, &flags).unwrap();
    let built = StrategyRegistry::with_builtins()
        .build(&sel, &StrategyDeps::default())
        .unwrap_or_else(|e| panic!("build failed for {name}: {e}"));
    let id = built.writer_id();
    (id.slot, id.name.clone())
}

// ---- A1 ---------------------------------------------------------------------------------

#[test]
fn test_a1_every_builtin_writer_should_report_the_memory_writer_slot() {
    for name in ["triggers", "tool", "triggers+tool", "off"] {
        let (slot, id_name) = writer_slot(name);

        assert_eq!(id_name, name);
        assert_eq!(slot, Slot::MemoryWriter, "writer {name:?}");
    }
}

#[test]
fn test_a1_the_tool_writers_should_not_report_the_recall_slot() {
    for name in ["tool", "triggers+tool"] {
        let (slot, _) = writer_slot(name);

        assert_ne!(slot, Slot::Recall, "writer {name:?}");
    }
}

// ---- A2 ---------------------------------------------------------------------------------

async fn first_receipt(system_prompt: &str) -> ContextReceipt {
    let provider = Script::new(vec![]);
    let mut cfg = config(provider.clone(), Opts::default());
    cfg.system_prompt = system_prompt.to_owned();
    let mut r = Rig {
        provider,
        agent: Agent::new(cfg),
    };
    r.turn("hello")
        .await
        .into_iter()
        .find_map(|e| match e {
            AgentEvent::ContextAssembled { receipt } => Some(receipt),
            _ => None,
        })
        .expect("a ContextAssembled receipt")
}

fn sys_block(r: &ContextReceipt) -> &hone_proto::BlockReceipt {
    r.blocks
        .iter()
        .find(|b| b.slot == Slot::SystemPrompt)
        .expect("a SystemPrompt block")
}

#[tokio::test]
async fn test_a2_system_prompt_params_should_be_the_sha256_of_its_text() {
    let text = "You are a test assistant.";

    let r = first_receipt(text).await;

    let params = serde_json::json!({ "text_sha256": sha256_hex(text.as_bytes()) });
    let expected = sha256_hex(serde_json::to_string(&params).unwrap().as_bytes());
    assert_eq!(sys_block(&r).strategy.params_sha256, expected);
    assert_ne!(
        sys_block(&r).strategy.params_sha256,
        sha256_hex(b"{}"),
        "no longer the empty-params hash"
    );
    // Name, slot, tokens and position are unchanged.
    assert_eq!(r.blocks[0].slot, Slot::SystemPrompt, "position 0");
    assert_eq!(sys_block(&r).strategy.name, "system_prompt");
    assert_eq!(sys_block(&r).tokens, estimate_text_tokens(text));
    assert!(sys_block(&r).sources.is_empty());
}

#[tokio::test]
async fn test_a2_same_prompt_should_give_same_params_hash_and_different_prompt_a_different_one() {
    let a1 = first_receipt("prompt A").await;
    let a2 = first_receipt("prompt A").await;
    let b = first_receipt("prompt B").await;

    assert_eq!(
        sys_block(&a1).strategy.params_sha256,
        sys_block(&a2).strategy.params_sha256
    );
    assert_ne!(
        sys_block(&a1).strategy.params_sha256,
        sys_block(&b).strategy.params_sha256
    );
}

#[tokio::test]
async fn test_a2_an_empty_system_prompt_should_hash_the_empty_text_not_null() {
    // The agent always sends a system message, even an empty one, so the
    // `null` form (no system message) is not reachable through `Agent`.
    let r = first_receipt("").await;

    let params = serde_json::json!({ "text_sha256": sha256_hex(b"") });
    let expected = sha256_hex(serde_json::to_string(&params).unwrap().as_bytes());
    assert_eq!(sys_block(&r).strategy.params_sha256, expected);
}

// ---- several system messages ---------------------------------------------------------------

#[tokio::test]
async fn test_a2_system_prompt_params_should_hash_only_the_first_of_several_system_messages() {
    use hone_memory::{InMemoryStore, Memory, MemoryKind, MemoryStore};
    use std::sync::Arc;
    let store = Arc::new(InMemoryStore::new());
    for (id, content) in [
        ("m-a", "prefer small commits when refactoring the parser"),
        ("m-b", "always run the database migration dry run first"),
    ] {
        store
            .record(Memory {
                id: id.to_owned(),
                content: content.to_owned(),
                tags: vec![],
                weight: 1.0,
                created_at: 1_000_000,
                decay_at: None,
                kind: MemoryKind::Feedback,
                description: None,
                embedding: None,
            })
            .await
            .unwrap();
    }
    let mut skills = hone_core::SkillRegistry::new();
    skills.register(hone_core::Skill {
        name: "refactor-helper".to_owned(),
        description: "about refactor-helper".to_owned(),
        triggers: vec!["refactor".to_owned()],
        tools: vec![],
        model: None,
        always: false,
        body: "Keep diffs small.".to_owned(),
    });
    let mut r = rig(
        vec![],
        Opts {
            memory: Some(store),
            skills: Some(Arc::new(skills)),
            ..Default::default()
        },
    );
    let params = serde_json::json!({ "text_sha256": sha256_hex(SYSTEM_PROMPT.as_bytes()) });
    let expected = sha256_hex(serde_json::to_string(&params).unwrap().as_bytes());

    let mut got = Vec::new();
    for input in ["refactor the parser", "run the database migration"] {
        let events = r.turn(input).await;
        got.extend(events.into_iter().find_map(|e| match e {
            AgentEvent::ContextAssembled { receipt } => Some(receipt),
            _ => None,
        }));
    }

    assert_eq!(got.len(), 2);
    let req = r.provider.request(0);
    assert!(
        req.messages[..3]
            .iter()
            .all(|m| m.role == hone_proto::Role::System),
        "recall and skills are system messages 1 and 2"
    );
    for (i, receipt) in got.iter().enumerate() {
        assert_eq!(
            sys_block(receipt).strategy.params_sha256,
            expected,
            "turn {}",
            i + 1
        );
    }
    let recall_ids = |r: &ContextReceipt| {
        r.blocks
            .iter()
            .find(|b| b.slot == Slot::Recall)
            .map(|b| format!("{:?}", b.sources))
    };
    assert_ne!(
        recall_ids(&got[0]),
        recall_ids(&got[1]),
        "control: the recalled memories differ between the turns"
    );
}
