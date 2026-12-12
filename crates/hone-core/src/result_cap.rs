//! Cap on a single tool result (`[context] tool_result_max_share`): a result larger
//! than a share of the request budget keeps its head and its tail and says how much
//! was cut from the middle.
//!
//! Whether a result is cut depends on its size alone, never on its content. A cut
//! result is never over the cap: room for the marker is reserved inside it.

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
}

/// Bytes searched for a line break near a cut point.
const LINE_WINDOW: usize = 200;
/// Most re-cuts of one string or array while it is still over the cap.
const MAX_ATTEMPTS: usize = 6;
/// Most strings of one result that are cut.
const MAX_STRINGS: usize = 16;
/// Smallest head-plus-tail size, in tokens, when the cap is tiny.
const MIN_KEPT: u32 = 8;
/// An array needs at least this many elements to lose its middle.
const MIN_ARRAY: usize = 4;

fn marker(removed: u32, percent: u32) -> String {
    format!(
        "[hone: cut about {removed} tokens from the middle of this tool result; it was larger than {percent}% of the context budget. Ask for less: read_file with an offset and limit, grep for what you need, or filter command output with grep, head or tail.]"
    )
}

/// Tokens the marker takes, with room for a big count.
fn marker_tokens(percent: u32) -> u32 {
    estimate_text_tokens(&marker(999_999, percent))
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

/// A text of `bytes` bytes has at most that many tokens (plus 4 of framing): when
/// that is within the cap there is nothing to measure.
fn surely_within(bytes: usize, cap: u32) -> bool {
    (bytes as u64) + 4 <= cap as u64
}

/// `text` cut to about `allowed` tokens (70% head, 30% tail) with a marker between,
/// or `None` when it is within `allowed` or too short to cut.
fn cut_to(text: &str, allowed: u32, percent: u32) -> Option<String> {
    let ends = token_end_offsets(text);
    if ends.len() as u64 <= allowed as u64 {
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
    let kept = ends.partition_point(|&e| e <= head_end) + ends.len()
        - ends.partition_point(|&e| e <= tail_start);
    let removed = ends.len().saturating_sub(kept) as u32;
    Some(format!("{head}\n{}\n{tail}", marker(removed, percent)))
}

/// Cut `original` so that `measure(cut)` is at most `target`, re-cutting smaller
/// while the measured result is still over (escapes and the marker cost tokens).
/// `other` is what the rest of the result already takes. `None` when the string
/// cannot be cut.
fn shrink(
    original: &str,
    target: u32,
    other: u32,
    percent: u32,
    measure: &mut dyn FnMut(&str) -> u32,
) -> Option<String> {
    let reserve = marker_tokens(percent).saturating_add(4);
    let mut allowed = target
        .saturating_sub(other)
        .saturating_sub(reserve)
        .max(MIN_KEPT);
    let mut last = None;
    for _ in 0..MAX_ATTEMPTS {
        let Some(cut) = cut_to(original, allowed, percent) else {
            break;
        };
        let size = measure(&cut);
        let done = size <= target;
        last = Some(cut);
        if done {
            break;
        }
        let over = size - target;
        let next = allowed.saturating_sub(over + over / 8 + 1);
        if next < MIN_KEPT {
            break;
        }
        allowed = next;
    }
    last
}

fn log_cut(cap: &ResultCap, before: u32, after: u32) {
    tracing::info!(
        tool = cap.tool.as_str(),
        before,
        after,
        "tool result cut to the cap"
    );
}

/// Cut `text` when it is over the cap. Returns the text to show and whether it was cut.
pub(crate) fn cap_text(text: String, cap: &ResultCap) -> (String, bool) {
    if surely_within(text.len(), cap.tokens) {
        return (text, false);
    }
    let before = estimate_text_tokens(&text);
    if before <= cap.tokens {
        return (text, false);
    }
    match shrink(&text, cap.tokens, 0, cap.percent, &mut |s| {
        estimate_text_tokens(s)
    }) {
        Some(cut) => {
            log_cut(cap, before, estimate_text_tokens(&cut));
            (cut, true)
        }
        None => (text, false),
    }
}

#[derive(Clone, PartialEq)]
enum Seg {
    Key(String),
    Idx(usize),
}

type Path = Vec<Seg>;

/// Path to the longest string not in `skip`.
fn longest_path(v: &Value, path: &mut Path, skip: &[Path], best: &mut Option<(usize, Path)>) {
    match v {
        Value::String(s) => {
            if !skip.contains(path) && best.as_ref().is_none_or(|(n, _)| s.len() > *n) {
                *best = Some((s.len(), path.clone()));
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                path.push(Seg::Idx(i));
                longest_path(item, path, skip, best);
                path.pop();
            }
        }
        Value::Object(map) => {
            for (k, item) in map {
                path.push(Seg::Key(k.clone()));
                longest_path(item, path, skip, best);
                path.pop();
            }
        }
        _ => {}
    }
}

fn node_at<'a>(v: &'a mut Value, path: &[Seg]) -> Option<&'a mut Value> {
    let mut cur = v;
    for seg in path {
        cur = match seg {
            Seg::Key(k) => cur.get_mut(k.as_str())?,
            Seg::Idx(i) => cur.get_mut(*i)?,
        };
    }
    Some(cur)
}

/// Path to the array with the longest serialized form (at least `MIN_ARRAY` elements).
fn largest_array(v: &Value, path: &mut Path, best: &mut Option<(usize, Path)>) {
    match v {
        Value::Array(items) => {
            if items.len() >= MIN_ARRAY {
                let size = serde_json::to_string(v).map_or(0, |s| s.len());
                if best.as_ref().is_none_or(|(n, _)| size > *n) {
                    *best = Some((size, path.clone()));
                }
            }
            for (i, item) in items.iter().enumerate() {
                path.push(Seg::Idx(i));
                largest_array(item, path, best);
                path.pop();
            }
        }
        Value::Object(map) => {
            for (k, item) in map {
                path.push(Seg::Key(k.clone()));
                largest_array(item, path, best);
                path.pop();
            }
        }
        _ => {}
    }
}

fn ser_tokens(v: &Value) -> u32 {
    estimate_text_tokens(&serde_json::to_string(v).unwrap_or_default())
}

/// Cut the longest strings of `value`, in place, until it is within the cap.
fn cut_strings(value: &mut Value, cap: &ResultCap, mut total: u32) -> bool {
    let mut skip: Vec<Path> = Vec::new();
    let mut cut_any = false;
    for _ in 0..MAX_STRINGS {
        if total <= cap.tokens {
            break;
        }
        let mut best = None;
        longest_path(value, &mut Vec::new(), &skip, &mut best);
        let Some((_, path)) = best else { break };
        let Some(Value::String(original)) = node_at(value, &path).map(std::mem::take) else {
            break;
        };
        if estimate_text_tokens(&original) <= cap.tokens / 10 {
            // The longest string is already short: strings cannot bring it under.
            if let Some(node) = node_at(value, &path) {
                *node = Value::String(original);
            }
            break;
        }
        let cut = shrink(&original, cap.tokens, 0, cap.percent, &mut |cand| {
            if let Some(node) = node_at(value, &path) {
                *node = Value::String(cand.to_owned());
            }
            ser_tokens(value)
        });
        match cut {
            Some(cut) => {
                if let Some(node) = node_at(value, &path) {
                    *node = Value::String(cut);
                }
                cut_any = true;
            }
            None => {
                if let Some(node) = node_at(value, &path) {
                    *node = Value::String(original);
                }
            }
        }
        skip.push(path);
        total = ser_tokens(value);
    }
    cut_any
}

/// Drop elements from the middle of the largest array of `value` (head about 70%,
/// tail about 30% of the room), with one marker string element between.
fn cut_array(value: &mut Value, cap: &ResultCap) -> bool {
    let mut best = None;
    largest_array(value, &mut Vec::new(), &mut best);
    let Some((_, path)) = best else {
        return false;
    };
    let Some(Value::Array(items)) = node_at(value, &path).map(std::mem::take) else {
        return false;
    };
    if let Some(node) = node_at(value, &path) {
        *node = Value::Array(Vec::new());
    }
    let other = ser_tokens(value);
    let element = |e: &Value| {
        estimate_text_tokens(&serde_json::to_string(e).unwrap_or_default()).saturating_sub(3)
    };
    let total = estimate_text_tokens(&serde_json::to_string(&items).unwrap_or_default());
    let mut room = cap
        .tokens
        .saturating_sub(other)
        .saturating_sub(marker_tokens(cap.percent));
    let mut result = None;
    for _ in 0..MAX_ATTEMPTS {
        let (head_budget, tail_budget) = (room as u64 * 7 / 10, room as u64 * 3 / 10);
        let (mut head, mut head_tokens) = (0usize, 0u64);
        while head < items.len() {
            let t = element(&items[head]) as u64;
            if head_tokens + t > head_budget {
                break;
            }
            head_tokens += t;
            head += 1;
        }
        let (mut tail, mut tail_tokens) = (0usize, 0u64);
        while tail + head < items.len() {
            let t = element(&items[items.len() - 1 - tail]) as u64;
            if tail_tokens + t > tail_budget {
                break;
            }
            tail_tokens += t;
            tail += 1;
        }
        if head + tail >= items.len() {
            break;
        }
        let removed = (total as u64).saturating_sub(head_tokens + tail_tokens) as u32;
        let mut kept: Vec<Value> = Vec::with_capacity(head + tail + 1);
        kept.extend_from_slice(&items[..head]);
        kept.push(Value::String(marker(removed, cap.percent)));
        kept.extend_from_slice(&items[items.len() - tail..]);
        if let Some(node) = node_at(value, &path) {
            *node = Value::Array(kept);
        }
        let size = ser_tokens(value);
        result = Some(size);
        if size <= cap.tokens {
            break;
        }
        let over = size - cap.tokens;
        let next = room.saturating_sub(over + over / 8 + 1);
        if next == 0 || next == room {
            break;
        }
        room = next;
    }
    if result.is_none()
        && let Some(node) = node_at(value, &path)
    {
        *node = Value::Array(items);
    }
    result.is_some()
}

/// Cut a JSON result when it is over the cap; returns the content to show and
/// whether it was cut.
///
/// A bare string is cut as text, inside the string. In a structure only the
/// longest strings are cut, in place; when that is not enough, elements are dropped
/// from the middle of the largest array. Both keep the result valid JSON. As a last
/// resort the serialized text is cut as plain text.
pub(crate) fn cap_json(mut value: Value, cap: &ResultCap) -> (String, bool) {
    let serialized = serde_json::to_string(&value).unwrap_or_default();
    if surely_within(serialized.len(), cap.tokens) {
        return (serialized, false);
    }
    let before = estimate_text_tokens(&serialized);
    if before <= cap.tokens {
        return (serialized, false);
    }
    if let Value::String(s) = &value {
        let cut = shrink(s, cap.tokens, 0, cap.percent, &mut |cand| {
            ser_tokens(&Value::String(cand.to_owned()))
        });
        return match cut {
            Some(cut) => {
                let out = serde_json::to_string(&Value::String(cut)).unwrap_or_default();
                log_cut(cap, before, estimate_text_tokens(&out));
                (out, true)
            }
            None => (serialized, false),
        };
    }
    let mut cut_any = cut_strings(&mut value, cap, before);
    if ser_tokens(&value) > cap.tokens {
        cut_any |= cut_array(&mut value, cap);
    }
    let out = serde_json::to_string(&value).unwrap_or_default();
    let after = estimate_text_tokens(&out);
    if after > cap.tokens {
        // Last resort: plain text with the marker.
        let (plain, cut) = cap_text(out, cap);
        if cut {
            log_cut(cap, before, estimate_text_tokens(&plain));
            return (plain, true);
        }
        return (plain, cut_any);
    }
    if cut_any {
        log_cut(cap, before, after);
    }
    (out, cut_any)
}

/// The hash a history dedup pointer names (`(hash {:016x})`), when `text` is one.
pub(crate) fn dedup_pointer_hash(text: &str) -> Option<u64> {
    let rest = text.strip_prefix("[duplicate content")?;
    let at = rest.find("(hash ")? + "(hash ".len();
    let hex: String = rest[at..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    u64::from_str_radix(&hex, 16).ok()
}
