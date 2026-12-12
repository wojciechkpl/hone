use std::collections::HashMap;

use hone_proto::{LongPromptRates, ModelId, PricingEntry};

use crate::date_suffix::strip_date_suffix;

/// A registry of per-model pricing data.
pub struct PricingTable {
    entries: HashMap<String, PricingEntry>,
}

impl PricingTable {
    /// Build a table pre-populated with known model prices.
    pub fn default_table() -> Self {
        let mut table = Self {
            entries: HashMap::new(),
        };

        // Source: https://platform.claude.com/docs/en/about-claude/pricing (2026-11-17).
        // `cache_creation` is the 5-minute write price: Hone uses the default ephemeral cache.
        // The Claude CLI mirrors Anthropic pricing, so both prefixes come from one list.
        // Haiku 5.5 also has a long-prompt tier (below); only the `anthropic:` entry carries it.
        // The CLI reports one usage total per turn, over many requests, so a tier chosen from
        // that total would overcharge most tool-using turns: `claude-cli:` stays at base rates.
        // (id, input, output, cache_read, cache_creation) per million tokens.
        const CLAUDE_PRICES: &[(&str, f64, f64, f64, f64)] = &[
            ("claude-fable-5-2", 8.0, 40.0, 0.20, 10.0),
            ("claude-mythos-5-2", 8.0, 40.0, 0.20, 10.0),
            ("claude-fable-5-1", 10.0, 50.0, 0.25, 12.50),
            ("claude-mythos-5-1", 10.0, 50.0, 0.25, 12.50),
            ("claude-fable-5", 10.0, 50.0, 1.0, 12.50),
            ("claude-mythos-5", 10.0, 50.0, 1.0, 12.50),
            ("claude-opus-5-5", 4.0, 20.0, 0.20, 5.0),
            ("claude-opus-5", 5.0, 25.0, 0.50, 6.25),
            ("claude-opus-4-8", 5.0, 25.0, 0.50, 6.25),
            ("claude-opus-4-7", 5.0, 25.0, 0.50, 6.25),
            ("claude-opus-4-6", 5.0, 25.0, 0.50, 6.25),
            ("claude-opus-4-5", 5.0, 25.0, 0.50, 6.25),
            ("claude-sonnet-5-5", 2.0, 10.0, 0.10, 2.50),
            ("claude-sonnet-5", 2.0, 10.0, 0.20, 2.50),
            ("claude-sonnet-4-6", 3.0, 15.0, 0.30, 3.75),
            ("claude-sonnet-4-5", 3.0, 15.0, 0.30, 3.75),
            // Haiku 5.5: these are the rates for prompts up to 100,000 tokens. Requests with
            // a longer prompt (input + cache reads + cache writes) pay 0.50 / 2.50 / 0.05 /
            // 0.625 for everything; see `HAIKU_5_5_LONG_PROMPT`.
            ("claude-haiku-5-5", 0.10, 0.50, 0.01, 0.125),
            // Keyed by alias; dated ids resolve via `strip_date_suffix`.
            ("claude-haiku-4-5", 1.0, 5.0, 0.10, 1.25),
        ];
        const HAIKU_5_5_LONG_PROMPT: LongPromptRates = LongPromptRates {
            above_prompt_tokens: 100_000,
            input_per_million: 0.50,
            output_per_million: 2.50,
            cache_read_per_million: Some(0.05),
            cache_creation_per_million: Some(0.625),
        };
        for prefix in ["anthropic", "claude-cli"] {
            for &(id, input, output, cache_read, cache_write) in CLAUDE_PRICES {
                table.insert(PricingEntry {
                    model: ModelId::new(format!("{prefix}:{id}")),
                    input_per_million: input,
                    output_per_million: output,
                    cache_read_per_million: Some(cache_read),
                    cache_creation_per_million: Some(cache_write),
                    long_prompt: (prefix == "anthropic" && id == "claude-haiku-5-5")
                        .then_some(HAIKU_5_5_LONG_PROMPT),
                });
            }
        }
        table.insert(PricingEntry {
            model: ModelId::new("anthropic:claude-haiku-3-5"),
            input_per_million: 0.80,
            output_per_million: 4.0,
            cache_read_per_million: Some(0.08),
            cache_creation_per_million: Some(1.00),
            long_prompt: None,
        });

        // Gemini CLI models
        table.insert(PricingEntry {
            model: ModelId::new("gemini-cli:gemini-2.5-pro"),
            input_per_million: 1.25,
            output_per_million: 10.0,
            cache_read_per_million: None,
            cache_creation_per_million: None,
            long_prompt: None,
        });
        table.insert(PricingEntry {
            model: ModelId::new("gemini-cli:gemini-2.5-flash"),
            input_per_million: 0.15,
            output_per_million: 0.60,
            cache_read_per_million: None,
            cache_creation_per_million: None,
            long_prompt: None,
        });

        // OpenAI models
        table.insert(PricingEntry {
            model: ModelId::new("openai:gpt-4o"),
            input_per_million: 2.50,
            output_per_million: 10.0,
            cache_read_per_million: Some(1.25),
            cache_creation_per_million: None,
            long_prompt: None,
        });
        table.insert(PricingEntry {
            model: ModelId::new("openai:gpt-4o-mini"),
            input_per_million: 0.15,
            output_per_million: 0.60,
            cache_read_per_million: Some(0.075),
            cache_creation_per_million: None,
            long_prompt: None,
        });

        table
    }

    /// Look up pricing for a model by its `ModelId`.
    ///
    /// An id ending in `-YYYY-MM-DD` that has no entry of its own is priced with
    /// its base id's entry (`openai:gpt-4o-2024-08-06` as `openai:gpt-4o`).
    pub fn get(&self, model: &ModelId) -> Option<&PricingEntry> {
        let id = model.as_str();
        self.entries
            .get(id)
            .or_else(|| strip_date_suffix(id).and_then(|base| self.entries.get(base)))
    }

    /// Add or replace a pricing entry (keyed by the entry's model ID).
    pub fn insert(&mut self, entry: PricingEntry) {
        self.entries.insert(entry.model.as_str().to_owned(), entry);
    }
}
