//! Cap on a single tool result (`[context] tool_result_max_share`): a result larger
//! than a share of the request budget keeps its head and its tail and says how much
//! was cut from the middle.

use serde_json::Value;

use crate::context::{estimate_text_tokens, token_end_offsets};

/// The cap in force when a result is added, and the tool it belongs to.
#[derive(Debug, Clone)]
pub(crate) struct ResultCap {
    /// Largest result, in Hone's own (cl100k) tokens.
    pub tokens: u32,
    /// The share as a whole percentage, for the marker.
    pub percent: u32,
    pub tool: String,
    /// Ids of the tool calls whose results were cut (shared with the agent, which
    /// counts them in the receipt even after history dedup swaps in a pointer).
    pub cut_ids: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

/// Start of every cut marker; the receipt counts messages that contain it.
pub(crate) const MARKER_START: &str = "[hone: cut about ";

/// Characters searched for a line break near a cut point.
const LINE_WINDOW: usize = 200;
/// Most re-cuts of one string while the serialized result is still over the cap.
const MAX_ATTEMPTS: usize = 5;

fn marker(removed: u32, percent: u32) -> String {
    format!(
        "{MARKER_START}{removed} tokens from the middle of this tool result; it was larger than {percent}% of the context window. Ask for less: read_file with an offset and limit, or filter command output with grep, head or tail.]"
    )
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// `text` cut to about `allowed` tokens (70% head, 30% tail) with a marker between,
/// or `None` when it is already within `allowed` or too short to cut.
fn cut_to(text: &str, allowed: u32, percent: u32) -> Option<String> {
    let ends = token_end_offsets(text);
    let total = ends.len() as u32;
    if total <= allowed {
        return None;
    }
    let head_tokens = (allowed as usize * 7 / 10).max(1);
    let tail_tokens = (allowed as usize).saturating_sub(head_tokens).max(1);
    if head_tokens + tail_tokens >= ends.len() {
        return None;
    }
    let h = floor_boundary(text, ends[head_tokens - 1]);
    let t = ceil_boundary(text, ends[ends.len() - tail_tokens - 1]);
    if t <= h {
        return None;
    }
    // Prefer to end the head at the end of a line, and start the tail at the start
    // of one, when a line break is within a window.
    let head_end = {
        let lo = floor_boundary(text, h.saturating_sub(LINE_WINDOW));
        text[lo..h].rfind('\n').map_or(h, |i| lo + i)
    };
    let tail_start = {
        let hi = ceil_boundary(text, t + LINE_WINDOW);
        text[t..hi].find('\n').map_or(t, |i| t + i + 1)
    };
    if tail_start <= head_end {
        return None;
    }
    let (head, tail) = (&text[..head_end], &text[tail_start..]);
    let kept =
        ends.partition_point(|&e| e <= head_end) + ends.iter().filter(|&&e| e > tail_start).count();
    let removed = (ends.len().saturating_sub(kept)) as u32;
    Some(format!("{head}\n{}\n{tail}", marker(removed, percent)))
}

/// Cut `text` when its estimate is over the cap. Returns the text to show.
pub(crate) fn cap_text(text: String, cap: &ResultCap) -> String {
    let before = estimate_text_tokens(&text);
    if before <= cap.tokens {
        return text;
    }
    match cut_to(&text, cap.tokens.saturating_sub(4), cap.percent) {
        Some(cut) => {
            tracing::info!(
                tool = cap.tool.as_str(),
                before,
                after = estimate_text_tokens(&cut),
                "tool result cut to the cap"
            );
            cut
        }
        None => text,
    }
}

enum Seg {
    Key(String),
    Idx(usize),
}

/// Path to the longest string not yet cut, with its length.
fn longest_path(v: &Value, path: &mut Vec<Seg>, best: &mut Option<(usize, Vec<Seg>)>) {
    match v {
        Value::String(s) if !s.contains(MARKER_START) => {
            if best.as_ref().is_none_or(|(n, _)| s.len() > *n) {
                *best = Some((
                    s.len(),
                    path.iter()
                        .map(|p| match p {
                            Seg::Key(k) => Seg::Key(k.clone()),
                            Seg::Idx(i) => Seg::Idx(*i),
                        })
                        .collect(),
                ));
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                path.push(Seg::Idx(i));
                longest_path(item, path, best);
                path.pop();
            }
        }
        Value::Object(map) => {
            for (k, item) in map {
                path.push(Seg::Key(k.clone()));
                longest_path(item, path, best);
                path.pop();
            }
        }
        _ => {}
    }
}

fn string_at<'a>(v: &'a mut Value, path: &[Seg]) -> Option<&'a mut String> {
    let mut cur = v;
    for seg in path {
        cur = match seg {
            Seg::Key(k) => cur.get_mut(k.as_str())?,
            Seg::Idx(i) => cur.get_mut(*i)?,
        };
    }
    match cur {
        Value::String(s) => Some(s),
        _ => None,
    }
}

/// Cut `value` when its estimate is over the cap. A bare string is measured and cut
/// as text; in a structure only the longest string values are cut, in place, so it
/// stays valid JSON.
pub(crate) fn cap_value(value: &mut Value, cap: &ResultCap) {
    let serialized =
        |v: &Value| estimate_text_tokens(&serde_json::to_string(v).unwrap_or_default());
    if let Value::String(s) = value {
        *s = cap_text(std::mem::take(s), cap);
        return;
    }
    let before = serialized(value);
    if before <= cap.tokens {
        return;
    }
    let mut cut_any = false;
    for _ in 0..MAX_ATTEMPTS {
        if serialized(value) <= cap.tokens {
            break;
        }
        let mut best = None;
        longest_path(value, &mut Vec::new(), &mut best);
        let Some((_, path)) = best else { break };
        let Some(original) = string_at(value, &path).map(std::mem::take) else {
            break;
        };
        let other = serialized(value);
        let own = estimate_text_tokens(&original);
        let mut allowed = cap.tokens.saturating_sub(other).max(cap.tokens / 10);
        let mut shown = original.clone();
        if own > allowed {
            // Escapes cost tokens in the serialized form: re-cut the original
            // smaller while that form is still over the cap.
            for _ in 0..MAX_ATTEMPTS {
                let Some(cut) = cut_to(&original, allowed.saturating_sub(4), cap.percent) else {
                    break;
                };
                if let Some(slot) = string_at(value, &path) {
                    *slot = cut.clone();
                }
                shown = cut;
                cut_any = true;
                let now = serialized(value);
                if now <= cap.tokens {
                    break;
                }
                let over = now - cap.tokens;
                let next = allowed.saturating_sub(over + over / 8 + 1);
                if next < 16 {
                    break;
                }
                allowed = next;
            }
        }
        if let Some(slot) = string_at(value, &path) {
            *slot = shown;
        }
        if !cut_any {
            break;
        }
    }
    if cut_any {
        tracing::info!(
            tool = cap.tool.as_str(),
            before,
            after = serialized(value),
            "tool result cut to the cap"
        );
    }
}
