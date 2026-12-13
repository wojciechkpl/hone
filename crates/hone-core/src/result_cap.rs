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
///   about 30%, one marker string element between (only when elements were dropped);
///   an element too big for its side is itself shrunk, not dropped, and a side that
///   would take every remaining element gets the whole room;
/// - **object:** fields small enough to keep whole stay whole, the room that is left
///   is split equally between the larger ones, and each is shrunk to its share; with
///   so many fields that a share is smaller than two markers, fields are dropped from
///   the middle in key order instead;
/// - **scalars:** kept.
///
/// `size` is `v`'s serialized size, already measured by the caller, so each subtree
/// is measured once on the way down.
fn shrink_sized(v: &Value, size: u32, room: u32, percent: u32) -> Value {
    if size <= room {
        return v.clone();
    }
    match v {
        Value::String(s) => {
            shrink_string(s, room, percent).map_or_else(|| v.clone(), Value::String)
        }
        Value::Array(items) => shrink_array(items, size, room, percent),
        Value::Object(map) => shrink_object(map, room, percent),
        _ => v.clone(),
    }
}

fn shrink_array(items: &[Value], size: u32, room: u32, percent: u32) -> Value {
    let n = items.len();
    // Each element measured alone, and its comma.
    let alone: Vec<u32> = items.iter().map(|e| sz(e) + 1).collect();
    // Inside the array an element costs less than alone (a `","` is one token, the
    // quotes of two neighbours merge), by about the same amount for every element:
    // the difference is spread in equal whole-token shares, the remainder one token
    // at a time, so the sizes add up to the array's own size less its brackets.
    let raw: i64 = alone.iter().map(|&a| i64::from(a)).sum();
    let count = n.max(1) as i64;
    let diff = i64::from(size.saturating_sub(2)) - raw;
    let (base, rem) = (diff.div_euclid(count), diff.rem_euclid(count));
    let sizes: Vec<u32> = alone
        .iter()
        .enumerate()
        .map(|(i, &a)| (i64::from(a) + base + i64::from((i as i64) < rem)).max(1) as u32)
        .collect();
    // suffix[i]: what elements i.. take together.
    let mut suffix = vec![0u32; n + 1];
    for i in (0..n).rev() {
        suffix[i] = suffix[i + 1].saturating_add(sizes[i]);
    }
    let all = room.saturating_sub(2);
    let usable = all.saturating_sub(marker_tokens(percent) + 1);
    let (head_room, tail_room) = (usable * 7 / 10, usable - usable * 7 / 10);
    let mut head: Vec<Value> = Vec::new();
    let mut head_used = 0u32;
    let mut next = 0usize;
    while next < n {
        let size = sizes[next];
        let last = next == n - 1;
        if head_used + size <= head_room {
            head.push(items[next].clone());
            head_used += size;
            next += 1;
            continue;
        }
        // Too big for its share of the head: shrink it, don't drop it. The only
        // element left gets the whole room; a small element that merely does not
        // fit the rest stays out whole.
        // The room is decided before the shrink, so an element is shrunk once: when
        // the elements after it fit the tail whole, it gets all the room they leave.
        let left = if last {
            all.saturating_sub(head_used)
        } else if suffix[next + 1] <= tail_room {
            all.saturating_sub(head_used + suffix[next + 1])
        } else {
            head_room - head_used
        };
        if (last || size > head_room / 4) && left > MIN_KEPT * 2 {
            let part = shrink_sized(
                &items[next],
                alone[next] - 1,
                left.saturating_sub(1),
                percent,
            );
            head_used += sz(&part) + 1;
            head.push(part);
            next += 1;
        }
        break;
    }
    let mut tail: Vec<Value> = Vec::new(); // in reverse
    let mut tail_used = 0u32;
    let mut end = n;
    while end > next {
        let size = sizes[end - 1];
        let only = end - 1 == next;
        if tail_used + size <= tail_room {
            tail.push(items[end - 1].clone());
            tail_used += size;
            end -= 1;
            continue;
        }
        let left = if only {
            all.saturating_sub(head_used + tail_used)
        } else {
            tail_room - tail_used
        };
        if (only || size > tail_room / 4) && left > MIN_KEPT * 2 {
            let part = shrink_sized(
                &items[end - 1],
                alone[end - 1] - 1,
                left.saturating_sub(1),
                percent,
            );
            tail.push(part);
            end -= 1;
        }
        break;
    }
    let mut out = head;
    if next < end {
        // Only the dropped elements count: a shrunk element reports its own cut.
        // measured together, as one array, so the size adjustment doesn't enter.
        let dropped = serde_json::to_string(&items[next..end]).unwrap_or_default();
        let removed = estimate_text_tokens(&dropped).saturating_sub(6);
        out.push(Value::String(marker(removed, percent)));
    }
    out.extend(tail.into_iter().rev());
    Value::Array(out)
}

fn shrink_object(map: &serde_json::Map<String, Value>, room: u32, percent: u32) -> Value {
    // What each field takes: its value, its key and the punctuation.
    let value_sizes: Vec<u32> = map.values().map(sz).collect();
    let cost: Vec<u32> = map
        .keys()
        .zip(&value_sizes)
        .map(|(k, v)| v + estimate_text_tokens(k).saturating_sub(4) + 3)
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
    let big_count = whole.iter().filter(|&&w| !w).count() as u32;
    if big_count > 0 && left / big_count < 2 * marker_tokens(percent) {
        // So many large fields that each one's share holds less than a marker and
        // what it marks (two markers' worth):
        // drop fields from the middle, in key order, as an array drops elements.
        return drop_middle_fields(map, &cost, &value_sizes, room, percent);
    }
    // The larger fields share what is left equally (each is bigger than the share).
    let share = left.checked_div(big_count).unwrap_or(0);
    let mut out = serde_json::Map::new();
    for (i, (k, v)) in map.iter().enumerate() {
        if whole[i] {
            out.insert(k.clone(), v.clone());
        } else {
            let overhead = cost[i] - value_sizes[i];
            out.insert(
                k.clone(),
                shrink_sized(v, value_sizes[i], share.saturating_sub(overhead), percent),
            );
        }
    }
    Value::Object(out)
}

/// Keep the first fields up to about 70% of the room and the last up to about 30%,
/// in the map's key order, with one marker field (key `…`) in between. A boundary
/// field too big for its side is shrunk, as the array code does, rather than
/// skipped.
fn drop_middle_fields(
    map: &serde_json::Map<String, Value>,
    cost: &[u32],
    value_sizes: &[u32],
    room: u32,
    percent: u32,
) -> Value {
    let marker_key_cost = 4;
    let usable = room
        .saturating_sub(2)
        .saturating_sub(marker_tokens(percent) + marker_key_cost);
    let (head_room, tail_room) = (usable * 7 / 10, usable - usable * 7 / 10);
    let entries: Vec<(&String, &Value)> = map.iter().collect();
    let n = entries.len();
    let mut head: Vec<(String, Value)> = Vec::new();
    let mut head_used = 0u32;
    let mut next = 0usize;
    while next < n {
        let c = cost[next];
        if head_used + c <= head_room {
            head.push((entries[next].0.clone(), entries[next].1.clone()));
            head_used += c;
            next += 1;
            continue;
        }
        let left = head_room - head_used;
        let overhead = c - value_sizes[next];
        if c > head_room / 4 && left > overhead + MIN_KEPT * 2 {
            let part = shrink_sized(entries[next].1, value_sizes[next], left - overhead, percent);
            head.push((entries[next].0.clone(), part));
            next += 1;
        }
        break;
    }
    let mut tail: Vec<(String, Value)> = Vec::new(); // in reverse
    let mut tail_used = 0u32;
    let mut end = n;
    while end > next {
        let c = cost[end - 1];
        if tail_used + c <= tail_room {
            tail.push((entries[end - 1].0.clone(), entries[end - 1].1.clone()));
            tail_used += c;
            end -= 1;
            continue;
        }
        let left = tail_room - tail_used;
        let overhead = c - value_sizes[end - 1];
        if c > tail_room / 4 && left > overhead + MIN_KEPT * 2 {
            let part = shrink_sized(
                entries[end - 1].1,
                value_sizes[end - 1],
                left - overhead,
                percent,
            );
            tail.push((entries[end - 1].0.clone(), part));
            end -= 1;
        }
        break;
    }
    let mut out = serde_json::Map::new();
    for (k, v) in head {
        out.insert(k, v);
    }
    if next < end {
        let removed: u32 = cost[next..end].iter().sum();
        out.insert(
            "\u{2026}".to_owned(),
            Value::String(marker(removed, percent)),
        );
    }
    for (k, v) in tail.into_iter().rev() {
        out.insert(k, v);
    }
    Value::Object(out)
}

/// Cut a JSON result when it is over the cap; returns the content to show and
/// whether it was cut.
///
/// The value is shrunk recursively (see [`shrink_sized`]) and stays valid JSON; the
/// room is scaled down and the shrink retried while the serialized result is still
/// over the cap. Only when the cap is smaller than the marker, or one object key is
/// itself larger than the cap (keys are never cut), is the serialized text cut as
/// plain text, and then it is no longer valid JSON.
pub(crate) fn cap_json(value: Value, cap: &ResultCap) -> (String, bool) {
    let serialized = serde_json::to_string(&value).unwrap_or_default();
    if surely_within(serialized.len(), cap.tokens) {
        return (serialized, false);
    }
    let before = estimate_text_tokens(&serialized);
    if before <= cap.tokens {
        return (serialized, false);
    }
    let size = before.saturating_sub(4);
    let mut room = cap.tokens.saturating_sub(4);
    if room > marker_tokens(cap.percent) {
        for _ in 0..MAX_ATTEMPTS {
            let out = serde_json::to_string(&shrink_sized(&value, size, room, cap.percent))
                .unwrap_or_default();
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
