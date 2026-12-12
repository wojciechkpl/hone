//! Building [`ContextReceipt`]s for the agent loop.
//!
//! A receipt names what a model call was given: ids, paths, hashes, names,
//! scores and counts, never text. See `docs/plans/context-receipts-spec.md`.

use hone_proto::{
    BlockReceipt, CompactionStep, ContextReceipt, Message, Role, ScoredSource, Slot, SourceRef,
    StrategyId, canonical_json_sha256, request_sha256, sha256_hex,
};

use crate::agent::{RECALL_RRF_K, SEMANTIC_RECALL_FETCH};
use crate::context::estimate_text_tokens;

/// What recall did for the current turn.
#[derive(Debug, Clone, Default)]
pub(crate) struct RecallInfo {
    /// Recalled memory ids, in prompt order.
    pub ids: Vec<String>,
    /// An embedder ran, so the result is a BM25 + semantic fusion.
    pub semantic: bool,
    /// Memories not sent: candidates beyond `top_k`, and recalled memories left out
    /// by the `[memory] max_tokens` budget.
    pub dropped: Vec<String>,
    pub duration_ms: u32,
    /// The recall limit and excluded kinds in effect.
    pub top_k: usize,
    /// `[memory] max_tokens` in effect.
    pub max_tokens: u32,
    pub exclude: Vec<String>,
    /// The id of a registered (non built-in) recaller, named as it is.
    pub custom: Option<StrategyId>,
    /// The built-in `fts5` recaller ran (named `fts5` in the receipt).
    pub fts5: bool,
}

/// What turn-1 context injection added.
#[derive(Debug, Clone)]
pub(crate) struct InjectionInfo {
    /// `SkeletonStrategy::as_str`.
    pub strategy: String,
    pub max_tokens: u32,
    pub gap_threshold: f32,
    pub tokens: u32,
    /// Tier-2 hits: (path, score), best first.
    pub hits: Vec<(String, f32)>,
}

/// A block a gathered context source added to the prompt (as one system message
/// right after the base system prompt).
#[derive(Debug, Clone)]
pub(crate) struct ExtraBlock {
    pub slot: Slot,
    pub strategy: StrategyId,
    /// The text that is sent (already redacted).
    pub text: String,
    pub sources: Vec<ScoredSource>,
}

/// The per-turn inputs of the context blocks (the history comes from the
/// context manager and the request itself).
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnContextInfo {
    pub recall: RecallInfo,
    pub skills: Vec<String>,
    pub injection: Option<InjectionInfo>,
    /// The active compactor: `trim-only`, else `graduated` (with phase compaction
    /// as `phase_compaction`).
    pub trim_only: bool,
    pub phase_compaction: bool,
    /// What document retrieval added this turn.
    pub retrieval: Option<RetrievalInfo>,
}

/// The document retrieval block of a turn.
#[derive(Debug, Clone)]
pub(crate) struct RetrievalInfo {
    pub strategy: StrategyId,
    /// Tokens of the section prefixed to the user message.
    pub tokens: u32,
    pub sources: Vec<ScoredSource>,
    pub dropped: Vec<SourceRef>,
}

fn strategy(slot: Slot, name: &str, params: &serde_json::Value) -> StrategyId {
    StrategyId {
        slot,
        name: name.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        params_sha256: canonical_json_sha256(params),
    }
}

fn block(
    slot: Slot,
    name: &str,
    params: &serde_json::Value,
    tokens: u32,
    sources: Vec<ScoredSource>,
    duration_ms: u32,
) -> BlockReceipt {
    BlockReceipt {
        slot,
        strategy: strategy(slot, name, params),
        tokens,
        sources,
        duration_ms,
    }
}

fn unscored(source: SourceRef) -> ScoredSource {
    ScoredSource {
        source,
        score: None,
    }
}

/// The receipt for the request made of `messages` (as sent, system prompt
/// first) and `tool_names`. `recall_at` and `skills_at` are the positions of
/// the recall and skills system messages in `messages`, when present.
///
/// `hashes` holds the hash of every message of `messages` (cached by the
/// context manager). The `History` block lists only the non-system messages
/// whose hash is not in `prev` (the previous receipt's), then `prev` is set to
/// the hashes of this request.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_receipt(
    turn: u32,
    call: u32,
    model: &str,
    messages: &[Message],
    tool_names: &[String],
    recall_at: Option<usize>,
    skills_at: Option<usize>,
    info: &TurnContextInfo,
    extras: &[ExtraBlock],
    compaction: Vec<CompactionStep>,
    hashes: &[String],
    prev: &mut std::collections::HashSet<String>,
) -> ContextReceipt {
    let tokens_of = |i: usize| {
        messages
            .get(i)
            .map_or(0, |m| estimate_text_tokens(&m.content.as_text()))
    };

    // The system-prompt block identifies its text: the SHA-256 of the request's first
    // message, the base prompt only (recall, skills and gathered sources are later system
    // messages with their own blocks). `null` when the first message is not a system
    // message. An empty prompt hashes "", even where an adapter then sends no system block.
    let system_text_sha256 = messages
        .first()
        .filter(|m| m.role == Role::System)
        .map(|m| sha256_hex(m.content.as_text().as_bytes()));
    let mut blocks = Vec::new();
    blocks.push(block(
        Slot::SystemPrompt,
        "system_prompt",
        &serde_json::json!({ "text_sha256": system_text_sha256 }),
        tokens_of(0),
        vec![],
        0,
    ));

    // Gathered sources sit right after the system prompt, in source order.
    for (i, extra) in extras.iter().enumerate() {
        blocks.push(BlockReceipt {
            slot: extra.slot,
            strategy: extra.strategy.clone(),
            tokens: tokens_of(1 + i),
            sources: extra.sources.clone(),
            duration_ms: 0,
        });
    }

    if let Some(at) = recall_at {
        let strategy_id = match &info.recall.custom {
            Some(id) => id.clone(),
            None => {
                let mut params = serde_json::json!({
                    "exclude": info.recall.exclude,
                    "limit": info.recall.top_k,
                    "max_tokens": info.recall.max_tokens,
                });
                let base = if info.recall.fts5 { "fts5" } else { "bm25" };
                let name = if info.recall.semantic {
                    params["rrf_k"] = serde_json::json!(RECALL_RRF_K);
                    params["semantic_fetch"] = serde_json::json!(SEMANTIC_RECALL_FETCH);
                    format!("{base}+semantic:rrf")
                } else {
                    base.to_owned()
                };
                strategy(Slot::Recall, &name, &params)
            }
        };
        let sources = info
            .recall
            .ids
            .iter()
            .map(|id| {
                unscored(SourceRef::Memory {
                    id: id.clone(),
                    version: None,
                })
            })
            .collect();
        blocks.push(BlockReceipt {
            slot: Slot::Recall,
            strategy: strategy_id,
            tokens: tokens_of(at),
            sources,
            duration_ms: info.recall.duration_ms,
        });
    }

    if let Some(at) = skills_at {
        let sources = info
            .skills
            .iter()
            .map(|name| unscored(SourceRef::Skill { name: name.clone() }))
            .collect();
        blocks.push(block(
            Slot::Skills,
            "skills:trigger",
            &serde_json::json!({}),
            tokens_of(at),
            sources,
            0,
        ));
    }

    // A retrieval that timed out has no sources and adds no block (only its mark in `dropped`).
    if let Some(r) = info.retrieval.as_ref().filter(|r| !r.sources.is_empty()) {
        blocks.push(BlockReceipt {
            slot: Slot::Retrieval,
            strategy: r.strategy.clone(),
            tokens: r.tokens,
            sources: r.sources.clone(),
            duration_ms: 0,
        });
    }

    if let Some(inj) = &info.injection {
        let sources = inj
            .hits
            .iter()
            .map(|(path, score)| ScoredSource {
                source: SourceRef::File {
                    path: std::path::PathBuf::from(path),
                    sha256: None,
                    lines: None,
                },
                score: Some(*score),
            })
            .collect();
        blocks.push(block(
            Slot::Injection,
            &format!("skeleton:{}", inj.strategy),
            &crate::strategy::skeleton_params(inj.max_tokens, inj.gap_threshold),
            inj.tokens,
            sources,
            0,
        ));
    }

    // History: the non-system messages of the request that are new or changed
    // since the previous receipt, with their request positions.
    let mut history_tokens = 0u32;
    let mut sources = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for (index, m) in messages.iter().enumerate() {
        if m.role == Role::System {
            continue;
        }
        let Some(hash) = hashes.get(index) else {
            continue;
        };
        history_tokens = history_tokens.saturating_add(estimate_text_tokens(&m.content.as_text()));
        current.push(hash);
        if !prev.contains(hash) {
            sources.push(unscored(SourceRef::Message {
                index,
                sha256: hash.clone(),
            }));
        }
    }
    let history_len = current.len() as u32;
    let history_root = sha256_hex(current.join("\n").as_bytes());
    *prev = current.into_iter().map(str::to_owned).collect();
    if history_len > 0 {
        blocks.push(block(
            Slot::History,
            if info.trim_only {
                "trim-only"
            } else {
                "graduated"
            },
            &serde_json::json!({ "phase": info.phase_compaction }),
            history_tokens,
            sources,
            0,
        ));
    }

    let dropped = info
        .recall
        .dropped
        .iter()
        .map(|id| SourceRef::Memory {
            id: id.clone(),
            version: None,
        })
        .chain(
            info.retrieval
                .iter()
                .flat_map(|r| r.dropped.iter().cloned()),
        )
        .collect();

    ContextReceipt {
        turn,
        call,
        model: model.to_owned(),
        request_sha256: request_sha256(messages, tool_names),
        blocks,
        dropped,
        compaction,
        tools_offered: tool_names.to_vec(),
        history_len,
        history_root,
        token_ratio: 1.0,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn system_params_sha(messages: &[Message]) -> String {
        let mut prev = std::collections::HashSet::new();
        let hashes: Vec<String> = messages.iter().map(|_| String::new()).collect();
        let r = build_receipt(
            1,
            1,
            "m",
            messages,
            &[],
            None,
            None,
            &TurnContextInfo::default(),
            &[],
            vec![],
            &hashes,
            &mut prev,
        );
        r.blocks
            .iter()
            .find(|b| b.slot == Slot::SystemPrompt)
            .expect("a SystemPrompt block")
            .strategy
            .params_sha256
            .clone()
    }

    #[test]
    fn test_system_prompt_params_should_be_null_when_the_request_has_no_system_message() {
        let got = system_params_sha(&[Message::user("hi")]);

        assert_eq!(got, sha256_hex(br#"{"text_sha256":null}"#));
        assert_ne!(got, sha256_hex(b"{}"));
    }

    #[test]
    fn test_system_prompt_params_should_ignore_a_system_message_that_is_not_first() {
        let got = system_params_sha(&[Message::user("hi"), Message::system("late")]);

        assert_eq!(got, sha256_hex(br#"{"text_sha256":null}"#));
    }
}
