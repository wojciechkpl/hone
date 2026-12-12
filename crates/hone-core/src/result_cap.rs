//! Cap on a single tool result (`[context] tool_result_max_share`): a result larger
//! than a share of the request budget keeps its head and its tail and says how much
//! was cut from the middle.
//!
//! Whether a result is cut depends on its size alone, never on its content. A cut
//! result is within the cap, with room for the marker reserved inside it, unless the
//! cap is smaller than the marker itself (about 70 tokens).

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
/// Smallest head-plus-tail size, in tokens, when the cap is tiny.
const MIN_KEPT: u32 = 8;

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

/// Serialized size of `v` in tokens, without the per-message framing.
fn sz(v: &Value) -> u32 {
    estimate_text_tokens(&serde_json::to_string(v).unwrap_or_default()).saturating_sub(4)
}

/// A string cut to `room` tokens (as a serialized JSON string), marker included.
fn shrink_string(s: &str, room: u32, percent: u32) -> Option<String> {
    shrink(s, room, 0, percent, &mut |cand| {
        sz(&Value::String(cand.to_owned()))
    })
}

/// `v` shrunk to about `room` serialized tokens: whole when it fits, otherwise
///
/// - **string:** head and tail around the marker;
/// - **array:** the first elements up to about 70% of the room and the last up to
///   about 30%, one marker string element between; an element too big for what is
///   left of its side is itself shrunk, not dropped;
/// - **object:** fields small enough to keep whole stay whole, the room that is left
///   is split between the larger ones in proportion to their size, and each is
///   shrunk to its share;
/// - **scalars:** kept.
fn shrink_value(v: &Value, room: u32, percent: u32) -> Value {
    if sz(v) <= room {
        return v.clone();
    }
    match v {
        Value::String(s) => {
            shrink_string(s, room, percent).map_or_else(|| v.clone(), Value::String)
        }
        Value::Array(items) => shrink_array(items, room, percent),
        Value::Object(map) => shrink_object(map, room, percent),
        _ => v.clone(),
    }
}

fn shrink_array(items: &[Value], room: u32, percent: u32) -> Value {
    let usable = room
        .saturating_sub(2)
        .saturating_sub(marker_tokens(percent) + 1);
    let (head_room, tail_room) = (usable * 7 / 10, usable - usable * 7 / 10);
    let element = |e: &Value| sz(e) + 1;
    let mut head: Vec<Value> = Vec::new();
    let mut head_used = 0u32;
    let mut next = 0usize;
    while next < items.len() {
        let size = element(&items[next]);
        if head_used + size <= head_room {
            head.push(items[next].clone());
            head_used += size;
            next += 1;
        } else {
            // Too big for its share of the head: shrink it, don't drop it. A small
            // element that merely does not fit the rest stays out whole.
            let left = head_room - head_used;
            if size > head_room / 4 && left >= MIN_KEPT * 2 {
                let part = shrink_value(&items[next], left.saturating_sub(1), percent);
                head_used += sz(&part) + 1;
                head.push(part);
                next += 1;
            }
            break;
        }
    }
    let mut tail: Vec<Value> = Vec::new(); // in reverse
    let mut tail_used = 0u32;
    let mut end = items.len();
    while end > next {
        let size = element(&items[end - 1]);
        if tail_used + size <= tail_room {
            tail.push(items[end - 1].clone());
            tail_used += size;
            end -= 1;
        } else {
            let left = tail_room - tail_used;
            if size > tail_room / 4 && left >= MIN_KEPT * 2 {
                let part = shrink_value(&items[end - 1], left.saturating_sub(1), percent);
                tail_used += sz(&part) + 1;
                tail.push(part);
            }
            break;
        }
    }
    let whole = sz(&Value::Array(items.to_vec()));
    let removed = whole.saturating_sub(head_used + tail_used);
    let mut out = head;
    out.push(Value::String(marker(removed, percent)));
    out.extend(tail.into_iter().rev());
    Value::Array(out)
}

fn shrink_object(map: &serde_json::Map<String, Value>, room: u32, percent: u32) -> Value {
    // What each field takes: its value, its key and the punctuation.
    let cost: Vec<u32> = map
        .iter()
        .map(|(k, v)| sz(v) + estimate_text_tokens(k).saturating_sub(4) + 3)
        .collect();
    let mut left = room.saturating_sub(2);
    // Fields that fit an equal share of what is left stay whole, smallest first.
    let mut order: Vec<usize> = (0..cost.len()).collect();
    order.sort_by_key(|&i| cost[i]);
    let mut whole = vec![false; cost.len()];
    for (n, &i) in order.iter().enumerate() {
        let fields_left = (order.len() - n) as u32;
        if cost[i] <= left / fields_left {
            whole[i] = true;
            left -= cost[i];
        } else {
            break;
        }
    }
    let big_total: u64 = order
        .iter()
        .filter(|&&i| !whole[i])
        .map(|&i| cost[i] as u64)
        .sum();
    let big_count = whole.iter().filter(|&&w| !w).count() as u32;
    if big_count > 0 && left / big_count < marker_tokens(percent) + MIN_KEPT {
        // So many large fields that each one's share is smaller than a marker:
        // drop fields from the middle, in key order, as an array drops elements.
        return drop_middle_fields(map, &cost, room, percent);
    }
    let mut out = serde_json::Map::new();
    for (i, (k, v)) in map.iter().enumerate() {
        if whole[i] {
            out.insert(k.clone(), v.clone());
        } else {
            let share = (left as u64 * cost[i] as u64 / big_total.max(1)) as u32;
            let overhead = cost[i] - sz(v);
            out.insert(
                k.clone(),
                shrink_value(v, share.saturating_sub(overhead), percent),
            );
        }
    }
    Value::Object(out)
}

/// Keep the first fields up to about 70% of the room and the last up to about 30%,
/// whole, in the map's key order, with one marker field (key `…`) in between.
fn drop_middle_fields(
    map: &serde_json::Map<String, Value>,
    cost: &[u32],
    room: u32,
    percent: u32,
) -> Value {
    let marker_key_cost = 4;
    let usable = room
        .saturating_sub(2)
        .saturating_sub(marker_tokens(percent) + marker_key_cost);
    let (head_room, tail_room) = (usable * 7 / 10, usable - usable * 7 / 10);
    let entries: Vec<(&String, &Value)> = map.iter().collect();
    let (mut head, mut head_used) = (0usize, 0u32);
    while head < entries.len() && head_used + cost[head] <= head_room {
        head_used += cost[head];
        head += 1;
    }
    let (mut tail, mut tail_used) = (0usize, 0u32);
    while head + tail < entries.len() {
        let c = cost[entries.len() - 1 - tail];
        if tail_used + c > tail_room {
            break;
        }
        tail_used += c;
        tail += 1;
    }
    let total: u32 = cost.iter().sum();
    let removed = total.saturating_sub(head_used + tail_used);
    let mut out = serde_json::Map::new();
    for (k, v) in &entries[..head] {
        out.insert((*k).clone(), (*v).clone());
    }
    out.insert(
        "\u{2026}".to_owned(),
        Value::String(marker(removed, percent)),
    );
    for (k, v) in &entries[entries.len() - tail..] {
        out.insert((*k).clone(), (*v).clone());
    }
    Value::Object(out)
}

/// Cut a JSON result when it is over the cap; returns the content to show and
/// whether it was cut.
///
/// The value is shrunk recursively (see [`shrink_value`]) and stays valid JSON; the
/// room is scaled down and the shrink retried while the serialized result is still
/// over the cap. Only when the cap is smaller than the marker is the serialized text
/// cut as plain text.
pub(crate) fn cap_json(value: Value, cap: &ResultCap) -> (String, bool) {
    let serialized = serde_json::to_string(&value).unwrap_or_default();
    if surely_within(serialized.len(), cap.tokens) {
        return (serialized, false);
    }
    let before = estimate_text_tokens(&serialized);
    if before <= cap.tokens {
        return (serialized, false);
    }
    let mut room = cap.tokens.saturating_sub(4);
    if room > marker_tokens(cap.percent) {
        for _ in 0..MAX_ATTEMPTS {
            let out =
                serde_json::to_string(&shrink_value(&value, room, cap.percent)).unwrap_or_default();
            let after = estimate_text_tokens(&out);
            if after <= cap.tokens {
                log_cut(cap, before, after);
                return (out, true);
            }
            let over = after - cap.tokens;
            room = room.saturating_sub(over + over / 8 + 1);
            if room <= marker_tokens(cap.percent) {
                break;
            }
        }
    }
    // Last resort: plain text with the marker.
    let (plain, cut) = cap_text(serialized, cap);
    (plain, cut)
}

/// Cap a stored tool message's text: shrunk as JSON when it parses as JSON, cut as
/// text otherwise. Returns the text and whether it was cut.
pub(crate) fn cap_stored(text: String, cap: &ResultCap) -> (String, bool) {
    if surely_within(text.len(), cap.tokens) {
        return (text, false);
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(value) => {
            let (out, cut) = cap_json(value, cap);
            if cut { (out, true) } else { (text, false) }
        }
        Err(_) => cap_text(text, cap),
    }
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
