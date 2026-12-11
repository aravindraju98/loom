//! Read-only tool calls that follow each other in one assistant turn run at the same time.
//!
//! The agent loop still takes every call through the same checks, in the order the model wrote them: arguments,
//! the repeat guard, the permission gate. Only the last step, running a tool that reads and changes nothing, is
//! started in the background instead of waited for. The finished calls are then recorded in call order, so the
//! model sees the same messages it always did, with no gaps in the order of their results.
//!
//! A call that is not a read waits for the reads before it to be recorded (a write may depend on what they
//! found, and a read after it must see its change), and so does a call identical to one still running (its repeat
//! has to be counted and its answer can say "unchanged"). The loop does that; this module holds the queue.
use crate::tools::ToolOut;
use serde_json::Value;
use tokio::task::JoinHandle;

/// Tools that only look, with no approval step and no side effects: `plan_mode_allows` lets all of them through.
/// Anything not named here runs on its own, in order.
pub fn is_parallel_read(name: &str) -> bool {
    matches!(name, "read_file" | "list_dir" | "glob" | "grep" | "code_map" | "use_skill")
}

/// What a call came to.
pub struct Done {
    pub ok: bool,
    pub output: String,
    /// the UI side of the result (a diff, a plan)
    pub extra: Option<Value>,
    pub ms: u64,
}

pub enum Outcome {
    /// settled already: refused, denied, repeated too often, or not a tool that runs in the background
    Ready(Done),
    /// running: the tool's result and how long it took
    Running(JoinHandle<(Result<ToolOut, String>, u64)>),
}

/// Calls of one turn waiting to be recorded, each with what the caller needs to record it (`M`).
pub struct Batch<M> {
    items: Vec<(M, Outcome)>,
}

impl<M> Batch<M> {
    pub fn new() -> Self {
        Batch { items: vec![] }
    }

    pub fn push(&mut self, meta: M, outcome: Outcome) {
        self.items.push((meta, outcome));
    }

    pub fn any(&self, f: impl Fn(&M) -> bool) -> bool {
        self.items.iter().any(|(m, _)| f(m))
    }

    /// Wait for what is still running and hand everything back in the order it was added, emptying the batch.
    pub async fn finish(&mut self) -> Vec<(M, Done)> {
        let items = std::mem::take(&mut self.items);
        let mut out = Vec::with_capacity(items.len());
        for (meta, outcome) in items {
            let done = match outcome {
                Outcome::Ready(d) => d,
                Outcome::Running(h) => match h.await {
                    Ok((Ok(t), ms)) => Done { ok: true, output: t.text, extra: t.ui, ms },
                    Ok((Err(e), ms)) => Done { ok: false, output: e, extra: None, ms },
                    // a tool that panicked ends its own call, not the run
                    Err(e) => Done { ok: false, output: format!("the tool stopped unexpectedly: {e}"), extra: None, ms: 0 },
                },
            };
            out.push((meta, done));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn running(text: &'static str, ms: u64) -> Outcome {
        Outcome::Running(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            (Ok(ToolOut::from(text.to_string())), ms)
        }))
    }

    fn ready(text: &str) -> Outcome {
        Outcome::Ready(Done { ok: false, output: text.into(), extra: None, ms: 0 })
    }

    #[tokio::test]
    async fn results_come_back_in_call_order_while_the_tools_ran_together() {
        let mut b = Batch::new();
        let t0 = Instant::now();
        // the slowest first, a refused call in the middle, the fastest last: they finish in the opposite order
        b.push(1, running("slow", 300));
        b.push(2, ready("refused"));
        b.push(3, running("medium", 200));
        b.push(4, running("fast", 100));
        let done = b.finish().await;
        let order: Vec<i32> = done.iter().map(|(m, _)| *m).collect();
        assert_eq!(order, [1, 2, 3, 4], "recorded as the model wrote them");
        let text: Vec<&str> = done.iter().map(|(_, d)| d.output.as_str()).collect();
        assert_eq!(text, ["slow", "refused", "medium", "fast"]);
        assert!(done[0].1.ok && !done[1].1.ok, "a refused call stays a failure");
        // 600 ms of work in one after another; together it takes about the slowest
        assert!(t0.elapsed() < Duration::from_millis(520), "ran together, took {:?}", t0.elapsed());
        assert!(b.finish().await.is_empty(), "finish empties the batch");
    }

    #[tokio::test]
    async fn a_failed_or_crashed_tool_ends_only_its_own_call() {
        let mut b = Batch::new();
        b.push("fails", Outcome::Running(tokio::spawn(async { (Err("no such file".to_string()), 3) })));
        b.push("panics", Outcome::Running(tokio::spawn(async { panic!("boom") })));
        b.push("fine", running("ok", 1));
        let done = b.finish().await;
        assert_eq!((done[0].1.ok, done[0].1.output.as_str(), done[0].1.ms), (false, "no such file", 3));
        assert!(!done[1].1.ok && done[1].1.output.contains("stopped unexpectedly"), "{}", done[1].1.output);
        assert!(done[2].1.ok && done[2].1.output == "ok");
    }

    #[test]
    fn only_tools_that_change_nothing_run_together() {
        for n in ["read_file", "list_dir", "glob", "grep", "code_map", "use_skill"] {
            assert!(is_parallel_read(n));
            assert!(crate::tools::is_builtin(n) && !crate::tools::needs_approval(n), "{n} must be a tool that changes nothing");
            assert!(crate::agent::plan_mode_allows(n, &Default::default()), "{n} is allowed in plan mode, which is read-only");
        }
        for n in ["write_file", "edit_file", "edit_lines", "move_file", "delete_file", "run_shell", "task_stop", "update_plan", "submit_plan", "web_fetch"] {
            assert!(!is_parallel_read(n), "{n} runs on its own");
        }
    }

    /// The real tools, started the way the agent loop starts them (a task holding a shared context), give the
    /// same answers as one after another, and the shared context stays usable.
    #[tokio::test]
    async fn real_tools_in_the_background_match_one_after_another() {
        use crate::tools::{self, Tier, ToolCtx};
        use serde_json::json;
        use std::sync::Arc;
        let ws = std::env::temp_dir().join(format!("harness_batch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join("src/a.py"), "def alpha():\n    return 1\n\ndef beta():\n    return alpha() + 1\n").unwrap();
        std::fs::write(ws.join("src/b.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(ws.join("notes.md"), "# notes\nalpha is here\n").unwrap();
        let calls = [
            ("read_file", json!({"path": "src/a.py"})),
            ("read_file", json!({"path": "src/b.txt", "offset": 2})),
            ("list_dir", json!({"path": "src"})),
            ("glob", json!({"pattern": "*.py"})),
            ("grep", json!({"pattern": "alpha"})),
            ("code_map", json!({"action": "find", "query": "alpha"})),
            ("read_file", json!({"path": "missing.txt"})),
        ];
        // one after another, on a context of its own (a read remembers what it showed)
        let seq = ToolCtx::new(ws.clone(), Tier::Medium, None);
        let mut expected = vec![];
        for (n, a) in &calls {
            expected.push(tools::run(n, a, &seq).await.map(|o| o.text));
        }
        // together, as the loop does it
        let shared = Arc::new(ToolCtx::new(ws.clone(), Tier::Medium, None));
        let mut b = Batch::new();
        for (i, (n, a)) in calls.iter().enumerate() {
            let (ctx, tool, args) = (shared.clone(), n.to_string(), a.clone());
            b.push(i, Outcome::Running(tokio::spawn(async move { (tools::run(&tool, &args, &ctx).await, 0) })));
        }
        let done = b.finish().await;
        assert_eq!(done.len(), calls.len());
        for ((i, d), want) in done.iter().zip(&expected) {
            match want {
                Ok(text) => assert!(d.ok && &d.output == text, "call {i} ({}): {:?} vs {:?}", calls[*i].0, d.output, text),
                Err(e) => assert!(!d.ok && &d.output == e, "call {i}: {:?} vs {:?}", d.output, e),
            }
        }
        assert!(!done[6].1.ok, "the missing file failed on its own");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn any_finds_a_waiting_call() {
        let mut b = Batch::new();
        b.push("read a", ready("x"));
        assert!(b.any(|m| *m == "read a") && !b.any(|m| *m == "read b"));
    }
}
