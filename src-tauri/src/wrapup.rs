//! Tidying up before "done": models often give their final answer with the checklist half ticked and a dev server
//! they started for a screenshot still running. When that is about to happen, the harness says so once and lets the
//! model update the plan and stop the server itself (it knows whether the user asked for the server to stay up).
use serde_json::{json, Value};

/// What a run has to tidy up. One reminder per run, so a model that keeps a server on purpose is not nagged.
#[derive(Default)]
pub struct State {
    /// steps not done in the latest `update_plan` of this run
    open_steps: usize,
    reminded: bool,
}

impl State {
    /// The model sent its checklist.
    pub fn plan(&mut self, steps: &Value) {
        self.open_steps = steps.as_array().into_iter().flatten().filter(|s| s["status"] != "done").count();
    }

    /// The note to give the model before it finishes, if something was left open. `servers` are the background
    /// tasks of this run that are still running and serve something: (id, command).
    pub fn note(&mut self, servers: &[(String, String)]) -> Option<Value> {
        if self.reminded || (self.open_steps == 0 && servers.is_empty()) {
            return None;
        }
        self.reminded = true;
        let mut text = "[Harness wrap-up, before you finish]".to_string();
        if self.open_steps > 0 {
            text.push_str(&format!(
                "\n- Your plan still shows {} step(s) not done. Call update_plan with the true status of every step. Do not mark a step done if you did not do it: say in your answer what is left.",
                self.open_steps
            ));
        }
        for (id, command) in servers {
            text.push_str(&format!("\n- {id} is still running: `{command}`. Stop it with task_stop, unless the user asked you to leave it running."));
        }
        text.push_str("\nThen reply with one short line; do not repeat your summary.");
        Some(json!({"role":"user","content":text,"ui":{"nudge":true,"notice":"wrapup"}}))
    }
}

/// Does this command start something that runs until it is stopped (a dev or file server)? A build or a test
/// suite in the background is not one: it ends by itself and the model is given its result.
pub fn is_server(command: &str) -> bool {
    let c = command.to_lowercase();
    if c.contains(" build") {
        return false;
    }
    const WORDS: &[&str] = &[
        "http-server",
        "http.server",
        "live-server",
        "npm run dev",
        "npm run serve",
        "npm run preview",
        "npm start",
        "pnpm dev",
        "yarn dev",
        "bun dev",
        "next dev",
        "npx serve",
        "vite",
        "flask run",
        "uvicorn",
        "runserver",
        "php -s ",
    ];
    // "vite" must not match "vitest"
    WORDS.iter().any(|w| c.match_indices(w).any(|(i, _)| !c[i + w.len()..].starts_with("st")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_told_apart_from_commands_that_end() {
        for c in ["npx -y http-server \"D:\\app\" -p 8123", "npm run dev", "python -m http.server 8000", "npx vite --port 5173"] {
            assert!(is_server(c), "{c}");
        }
        for c in ["npm test", "cargo build", "npx vite build", "npx vitest run", "node --test"] {
            assert!(!is_server(c), "{c}");
        }
    }

    #[test]
    fn reminds_once_and_only_when_something_is_open() {
        let mut s = State::default();
        assert!(s.note(&[]).is_none());
        s.plan(&json!([{"step":"a","status":"done"},{"step":"b","status":"in_progress"}]));
        let n = s.note(&[("bg-1".into(), "npm run dev".into())]).unwrap();
        let t = n["content"].as_str().unwrap();
        assert!(t.contains("1 step(s)") && t.contains("bg-1") && t.contains("task_stop"), "{t}");
        assert_eq!(n["ui"]["notice"], "wrapup");
        assert!(s.note(&[("bg-1".into(), "npm run dev".into())]).is_none());
    }
}
