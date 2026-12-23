//! Keeping a conversation inside a small local context window.
//!
//! Old tool outputs are the bulk of an agent transcript, so when the prompt nears the window
//! they are replaced by one-line stubs, oldest and superseded first, without calling the model.
//! Pruning is done in one big step (down to about half the budget) and the decision is persisted
//! on the message (`ui.elided`), so later requests send identical text and the KV cache keeps
//! matching instead of being invalidated every turn.
use serde_json::{json, Value};
use std::collections::HashSet;

/// Rough tokens for text when the server hasn't told us (≈3.5 chars/token for code and English).
pub fn estimate_tokens(chars: usize) -> usize {
    chars * 2 / 7 + 1
}

/// What one attached picture costs the context, in characters (about 700 tokens; servers differ).
pub const IMAGE_CHARS: usize = 2400;

fn msg_chars(m: &Value) -> usize {
    let mut n = m["content"].as_str().map(|s| s.len()).unwrap_or(0) + 16;
    if m["role"] == "user" {
        n += m["ui"]["images"].as_array().map(|a| a.len()).unwrap_or(0) * IMAGE_CHARS;
    }
    if let Some(tc) = m["tool_calls"].as_array() {
        for c in tc {
            n += c["function"]["arguments"].as_str().map(|s| s.len()).unwrap_or(0) + 24;
        }
    }
    n
}

pub fn is_elided(m: &Value) -> bool {
    m["ui"]["elided"].as_bool().unwrap_or(false)
}

/// The text sent in place of an elided tool result.
pub fn stub(m: &Value) -> String {
    let name = m["name"].as_str().unwrap_or("tool");
    let n = m["content"].as_str().map(|s| s.len()).unwrap_or(0);
    let first = m["content"].as_str().and_then(|s| s.lines().next()).unwrap_or("").chars().take(120).collect::<String>();
    format!("[{name} output removed to save context: {n} chars, began \"{first}\". Run the tool again if you need it.]")
}

/// Characters this message will take when sent.
pub fn sent_chars(m: &Value) -> usize {
    if is_elided(m) {
        stub(m).len() + 16
    } else {
        msg_chars(m)
    }
}

pub struct Budget {
    /// context window in tokens
    pub ctx: usize,
    /// tokens kept free for the reply
    pub reserve: usize,
    /// tokens of system prompt + tool schemas
    pub fixed: usize,
    /// measured chars per token from the last server response (None = use the estimate)
    pub chars_per_token: Option<f64>,
}

impl Budget {
    pub fn new(ctx: usize, fixed_chars: usize) -> Self {
        let reserve = (ctx / 8).clamp(1024, 8192);
        Budget { ctx, reserve, fixed: estimate_tokens(fixed_chars), chars_per_token: None }
    }
    pub fn tokens(&self, chars: usize) -> usize {
        match self.chars_per_token {
            Some(r) if r > 0.5 => (chars as f64 / r) as usize + 1,
            _ => estimate_tokens(chars),
        }
    }
    pub fn available(&self) -> usize {
        self.ctx.saturating_sub(self.reserve + self.fixed)
    }
    pub fn used(&self, msgs: &[Value]) -> usize {
        self.tokens(msgs.iter().map(sent_chars).sum())
    }
}

/// tool_call_id -> path argument of read_file calls, and paths later changed, for "superseded" checks
fn read_paths(msgs: &[Value]) -> Vec<(usize, String)> {
    // index of the tool message, path it read
    let mut calls: Vec<(String, String)> = vec![];
    for m in msgs {
        if let Some(tc) = m["tool_calls"].as_array() {
            for c in tc {
                let name = c["function"]["name"].as_str().unwrap_or("");
                let args: Value = serde_json::from_str(c["function"]["arguments"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
                if let Some(p) = args["path"].as_str() {
                    if matches!(name, "read_file" | "edit_file" | "edit_lines" | "write_file") {
                        calls.push((c["id"].as_str().unwrap_or("").to_string(), format!("{name}\u{1}{p}")));
                    }
                }
            }
        }
    }
    msgs.iter()
        .enumerate()
        .filter(|(_, m)| m["role"] == "tool")
        .filter_map(|(i, m)| {
            let id = m["tool_call_id"].as_str()?;
            calls.iter().find(|(c, _)| c == id).map(|(_, k)| (i, k.clone()))
        })
        .collect()
}

/// Decide which tool results to elide so the history fits. Returns indices into `msgs`
/// (newly elided only). `keep_recent` most recent tool results are never touched.
pub fn plan_prune(msgs: &[Value], b: &Budget, keep_recent: usize) -> Vec<usize> {
    let avail = b.available();
    if avail == 0 || b.used(msgs) <= avail * 85 / 100 {
        return vec![];
    }
    let target = avail / 2;
    let tool_idx: Vec<usize> = msgs.iter().enumerate().filter(|(_, m)| m["role"] == "tool" && !is_elided(m)).map(|(i, _)| i).collect();
    let protected: HashSet<usize> = tool_idx.iter().rev().take(keep_recent).copied().collect();

    // 1) reads of a file that was read or changed again later: the old content is stale anyway
    let mut order: Vec<usize> = vec![];
    let rp = read_paths(msgs);
    for (k, (i, key)) in rp.iter().enumerate() {
        let (name, path) = key.split_once('\u{1}').unwrap_or(("", ""));
        if name != "read_file" || protected.contains(i) || is_elided(&msgs[*i]) {
            continue;
        }
        if rp[k + 1..].iter().any(|(_, later)| later.split_once('\u{1}').map(|(_, p)| p) == Some(path)) {
            order.push(*i);
        }
    }
    // 2) then everything else, oldest first, biggest savings among equals
    for i in &tool_idx {
        if !protected.contains(i) && !order.contains(i) {
            order.push(*i);
        }
    }

    let mut used = b.used(msgs);
    let mut out = vec![];
    for i in order {
        if used <= target {
            break;
        }
        let m = &msgs[i];
        let saved = b.tokens(msg_chars(m)).saturating_sub(b.tokens(stub(m).len() + 16));
        if saved < 40 {
            continue; // not worth breaking the cache for
        }
        used = used.saturating_sub(saved);
        out.push(i);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Summaries. When dropping tool outputs is not enough, the oldest part of the conversation is
// replaced by one `summary` message: the user's own requests verbatim (so the objective can never
// be paraphrased away) plus a model-written briefing (objective, directives, plan, progress,
// findings, next step). The message lives in the transcript at the cut point; everything before
// the last one is simply not sent. Like pruning it is one big step, so the prompt prefix stays
// byte-stable afterwards and the KV cache keeps matching.

pub const SUMMARY_ROLE: &str = "summary";

pub fn is_summary(m: &Value) -> bool {
    m["role"] == SUMMARY_ROLE
}

/// Index where the live history starts: the last summary message, or 0.
pub fn live_start(msgs: &[Value]) -> usize {
    msgs.iter().rposition(is_summary).unwrap_or(0)
}

/// Summarise only when pruning left the prompt above this share of the available budget.
const SUMMARY_TRIGGER_PCT: usize = 75;
/// The recent tail kept verbatim is at most this share of the available budget.
const TAIL_SHARE_PCT: usize = 25;
/// User requests kept verbatim: the first (usually the objective) plus the newest few.
const KEEP_FIRST_REQUESTS: usize = 1;
const KEEP_LAST_REQUESTS: usize = 4;
const REQUEST_CHARS: usize = 1500;

pub fn needs_summary(live: &[Value], b: &Budget) -> bool {
    let avail = b.available();
    avail > 0 && b.used(live) > avail * SUMMARY_TRIGGER_PCT / 100
}

/// Where to cut `live`: messages `[..cut]` get summarised, `[cut..]` stay verbatim. The cut sits
/// before a user/assistant message so a tool call is never separated from its results. `None` when
/// there is nothing worth summarising.
pub fn plan_summary(live: &[Value], b: &Budget) -> Option<usize> {
    let tail_budget = b.available() * TAIL_SHARE_PCT / 100;
    let n = live.len();
    let mut cut = None;
    for i in 1..n {
        if live[i]["role"] == "tool" {
            continue;
        }
        if b.tokens(live[i..].iter().map(sent_chars).sum()) <= tail_budget {
            cut = Some(i);
            break;
        }
    }
    // even the newest turn is huge: keep just it
    let cut = cut.or_else(|| (1..n).rev().find(|&i| live[i]["role"] != "tool"))?;
    let head = &live[..cut];
    // a handful of tiny messages is not worth a model call or a cache break
    (head.len() >= 4 && b.tokens(head.iter().map(sent_chars).sum()) >= 400).then_some(cut)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}… [+{} chars]", s.chars().count() - max)
    }
}

/// The part of the old conversation the summariser reads: compact, oldest first.
pub fn render_for_summary(head: &[Value], max_chars: usize) -> String {
    let render = |scale: usize| -> String {
        let mut out = String::new();
        for m in head {
            let c = m["content"].as_str().unwrap_or("");
            match m["role"].as_str().unwrap_or("") {
                SUMMARY_ROLE => out.push_str(&format!("PREVIOUS SUMMARY:\n{}\n\n", c)),
                "user" => out.push_str(&format!("USER: {}\n\n", clip(c, 3000 / scale))),
                "assistant" => {
                    if !c.trim().is_empty() {
                        out.push_str(&format!("ASSISTANT: {}\n", clip(c, 1200 / scale)));
                    }
                    for tc in m["tool_calls"].as_array().into_iter().flatten() {
                        let args = tc["function"]["arguments"].as_str().unwrap_or("");
                        out.push_str(&format!("  CALL {}({})\n", tc["function"]["name"].as_str().unwrap_or("?"), clip(args, 240 / scale)));
                    }
                    out.push('\n');
                }
                "tool" => {
                    let name = m["name"].as_str().unwrap_or("tool");
                    let ok = m["ui"]["ok"].as_bool().unwrap_or(true);
                    // the checklist is the plan itself: never squeeze it
                    let cap = if name == "update_plan" { 1000 } else { 400 / scale };
                    let body = if is_elided(m) { format!("(output dropped, {} chars)", c.len()) } else { clip(c, cap) };
                    out.push_str(&format!("  RESULT {}{}: {}\n\n", name, if ok { "" } else { " FAILED" }, body));
                }
                _ => {}
            }
        }
        out
    };
    let mut scale = 1;
    let mut s = render(scale);
    while s.len() > max_chars && scale < 8 {
        scale *= 2;
        s = render(scale);
    }
    if s.len() > max_chars {
        // keep the start (objective, previous summary) and the newest part
        let a: String = s.chars().take(max_chars / 4).collect();
        let skip = s.chars().count() - (max_chars - max_chars / 4);
        let z: String = s.chars().skip(skip).collect();
        s = format!("{a}\n[… middle of the log omitted …]\n{z}");
    }
    s
}

/// The user's requests found in `head`, oldest first, carrying forward those already kept by an
/// earlier summary (`ui.requests`).
pub fn collect_requests(head: &[Value]) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    for m in head {
        if is_summary(m) {
            all.extend(m["ui"]["requests"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)));
        } else if m["role"] == "user" && m["ui"]["notice"] != "wrapup" {
            let t = m["content"].as_str().unwrap_or("").trim();
            if !t.is_empty() {
                all.push(clip(t, REQUEST_CHARS));
            }
        }
    }
    if all.len() > KEEP_FIRST_REQUESTS + KEEP_LAST_REQUESTS {
        let tail = all.split_off(all.len() - KEEP_LAST_REQUESTS);
        all.truncate(KEEP_FIRST_REQUESTS);
        all.extend(tail);
    }
    all
}

/// The summary message to insert at the cut. `notes` is the model's briefing.
pub fn build_summary(requests: Vec<String>, notes: &str, covered: usize) -> Value {
    let mut text = String::from("[Earlier conversation was compacted to save context. This summary replaces those messages; treat it as ground truth and keep working toward the objective.]\n");
    if !requests.is_empty() {
        text.push_str("\n## User requests (verbatim, oldest first)\n");
        for (i, r) in requests.iter().enumerate() {
            text.push_str(&format!("{}. {}\n", i + 1, r));
        }
    }
    text.push('\n');
    text.push_str(notes.trim());
    json!({"role": SUMMARY_ROLE, "content": text, "ui": {"requests": requests, "covered": covered}})
}

/// Prompt for the summariser model.
pub const SUMMARY_SYSTEM: &str = "You compress an AI coding agent's work log into a briefing so the work can continue after the original messages are deleted. Be faithful and specific; never invent facts. Reply with exactly these markdown sections, terse bullets, under 350 words in total:\n\n## Objective\nThe user's overall goal in one or two sentences, in the user's own terms.\n## Directives\nStanding instructions, constraints and decisions from the user (style, files or tools to avoid or prefer, answers to questions). Quote exact wording where it matters. Write \"none\" if there are none.\n## Plan\nNumbered steps, each marked [done], [doing] or [todo]. Update the previous plan if there is one.\n## Progress\nWhat has been done: files created or changed (full paths), commands that mattered, and their outcomes.\n## Findings\nFacts needed later: paths, names, values, errors and their causes, and approaches that failed and must not be repeated.\n## Next\nThe single immediate next action.\n\nIf a PREVIOUS SUMMARY is present, merge it: keep what is still true, update statuses, drop what is obsolete. Do not answer the user, call tools or add commentary.";

/// What the model receives as history: messages before the last summary are dropped, the summary
/// is sent as a user message (merged into the next one when that is a user message too, since some
/// chat templates insist on alternation). `strip` converts each message to its wire form.
pub fn wire(live: &[Value], strip: &dyn Fn(&Value) -> Value) -> Vec<Value> {
    let mut out: Vec<Value> = live.iter().map(strip).collect();
    if let Some(first) = out.first_mut() {
        if first["role"] == SUMMARY_ROLE {
            first["role"] = json!("user");
        }
    }
    if live.first().map(is_summary).unwrap_or(false) && out.len() > 1 && out[1]["role"] == "user" {
        let a = out[0]["content"].as_str().unwrap_or("").to_string();
        if let Some(parts) = out[1]["content"].as_array().cloned() {
            // a request with pictures: the briefing goes in front, as text
            let mut merged = vec![json!({"type": "text", "text": format!("{a}\n\n## Current request")})];
            merged.extend(parts);
            out[1]["content"] = json!(merged);
        } else {
            let b = out[1]["content"].as_str().unwrap_or("").to_string();
            out[1]["content"] = json!(format!("{a}\n\n## Current request\n{b}"));
        }
        out.remove(0);
    }
    out
}

/// Mark messages elided (persisted by the UI via the `pruned` event).
pub fn apply(msgs: &mut [Value], idx: &[usize]) {
    for &i in idx {
        if let Some(m) = msgs.get_mut(i) {
            if !m["ui"].is_object() {
                m["ui"] = json!({});
            }
            m["ui"]["elided"] = json!(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, path: &str) -> Value {
        json!({"role":"assistant","content":"","tool_calls":[{"id":id,"type":"function","function":{"name":name,"arguments":json!({"path":path}).to_string()}}]})
    }
    fn result(id: &str, name: &str, size: usize) -> Value {
        json!({"role":"tool","tool_call_id":id,"name":name,"content":"x".repeat(size)})
    }

    fn user(t: &str) -> Value {
        json!({"role":"user","content":t})
    }

    #[test]
    fn summary_cuts_at_a_turn_boundary_and_keeps_requests() {
        let mut msgs = vec![user("Build the parser and keep the public API stable.")];
        for i in 0..12 {
            let id = format!("c{i}");
            msgs.push(call(&id, "read_file", &format!("f{i}")));
            msgs.push(result(&id, "read_file", 3000));
        }
        msgs.push(user("also add tests"));
        let b = Budget::new(8192, 1000);
        assert!(needs_summary(&msgs, &b));
        let cut = plan_summary(&msgs, &b).expect("cut");
        assert!(msgs[cut]["role"] != "tool", "never cut between a call and its result");
        assert!(cut >= 4);
        let reqs = collect_requests(&msgs[..cut]);
        assert!(reqs[0].starts_with("Build the parser"));
        let s = build_summary(reqs, "## Objective\nparser", cut);
        assert!(s["content"].as_str().unwrap().contains("Build the parser and keep the public API stable."));
        // after inserting it, the live history starts at the summary and fits comfortably
        let mut next = vec![s];
        next.extend(msgs[cut..].iter().cloned());
        assert!(b.used(&next) < b.available() * 75 / 100);
        assert_eq!(live_start(&next), 0);
    }

    #[test]
    fn requests_are_capped_and_carried_across_summaries() {
        let prev = build_summary((1..=5).map(|i| format!("r{i}")).collect(), "n", 10);
        let head = vec![prev, user("r6"), user("r7")];
        let r = collect_requests(&head);
        assert_eq!(r, vec!["r1", "r4", "r5", "r6", "r7"]);
    }

    #[test]
    fn wire_turns_summary_into_a_user_message_and_merges_with_next_user() {
        let live = vec![build_summary(vec!["goal".into()], "## Objective\ng", 3), user("next"), json!({"role":"assistant","content":"ok"})];
        let w = wire(&live, &|m| m.clone());
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["role"], "user");
        let c = w[0]["content"].as_str().unwrap();
        assert!(c.contains("goal") && c.ends_with("next"));
        // followed by an assistant message: stays a separate user message
        let live = vec![build_summary(vec![], "x", 1), json!({"role":"assistant","content":"ok"})];
        let w = wire(&live, &|m| m.clone());
        assert_eq!((w.len(), w[0]["role"].as_str()), (2, Some("user")));
    }

    #[test]
    fn render_respects_the_size_limit_and_keeps_plan_results() {
        let mut msgs = vec![user("goal")];
        for i in 0..60 {
            msgs.push(call(&format!("c{i}"), "read_file", "f"));
            msgs.push(result(&format!("c{i}"), "read_file", 5000));
        }
        let s = render_for_summary(&msgs, 6000);
        assert!(s.len() <= 6200, "{}", s.len());
        assert!(s.starts_with("USER: goal"));
    }

    #[test]
    fn under_budget_prunes_nothing() {
        let msgs = vec![json!({"role":"user","content":"hi"}), call("a", "read_file", "f"), result("a", "read_file", 1000)];
        assert!(plan_prune(&msgs, &Budget::new(16_384, 2000), 2).is_empty());
    }

    #[test]
    fn prunes_superseded_then_oldest_and_keeps_recent() {
        let mut msgs = vec![json!({"role":"user","content":"go"})];
        // f read twice: the first read is superseded and goes first even though "g" is older
        for (id, name, path) in [("g", "read_file", "g"), ("a", "read_file", "f"), ("b", "list_dir", "."), ("c", "read_file", "f"), ("d", "read_file", "h")] {
            msgs.push(call(id, name, path));
            msgs.push(result(id, name, 12_000));
        }
        let b = Budget::new(16_384, 2000);
        let p = plan_prune(&msgs, &b, 2);
        assert!(!p.is_empty());
        assert_eq!(p[0], 4, "superseded read of f first");
        // the two most recent results are protected
        assert!(!p.contains(&8) && !p.contains(&10));
        let before = b.used(&msgs);
        apply(&mut msgs, &p);
        // back under the trigger; the protected recent results alone are ~half the window here
        assert!(b.used(&msgs) < b.available() * 85 / 100, "{} -> {}", before, b.used(&msgs));
        assert_eq!(p.len(), 3);
        assert!(stub(&msgs[4]).contains("read_file output removed"));
        // already-elided messages are stable: a second pass with the same history does nothing new
        assert!(plan_prune(&msgs, &b, 2).is_empty());
    }
}
