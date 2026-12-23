//! Local-model evals: small, realistic agent tasks run against the loaded model, checked by
//! looking at the files afterwards. They show how well a model drives these tools (edit success,
//! whole-file rewrites, tool-call parse recoveries, turns, time) so settings can be chosen on data.
use crate::agent::{run_headless, RunArgs};
use crate::store::data_dir;
use crate::util::LockExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

type Check = fn(&Path, &str) -> Result<(), String>;

pub struct Scenario {
    pub id: &'static str,
    pub name: &'static str,
    pub prompt: &'static str,
    files: fn() -> Vec<(&'static str, String)>,
    check: Check,
    /// programs the scenario runs (python, node): it is skipped on a PC without them
    pub needs: &'static [&'static str],
    /// the agent's turn limit: tasks that need a test run and a second try get more
    pub turns: u32,
}

fn read(ws: &Path, p: &str) -> Result<String, String> {
    std::fs::read_to_string(ws.join(p)).map(|s| s.replace("\r\n", "\n")).map_err(|_| format!("{p} is missing"))
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn big_js() -> String {
    let mut s = String::from("// utility helpers\n'use strict';\n\n");
    for i in 1..=60 {
        s.push_str(&format!("export function helper{i}(x) {{\n  // step {i}\n  return x * {i} + {};\n}}\n\n", i % 7));
    }
    s
}

fn big_config() -> String {
    let mut s = String::from("// generated settings\n");
    for i in 1..=400 {
        if i == 263 {
            s.push_str("export const MAX_RETRIES = 7;\n");
        } else {
            s.push_str(&format!("export const SETTING_{i} = {};\n", (i * 37) % 101));
        }
    }
    s
}

const SHOP_MODULES: [&str; 20] = [
    "shop/inventory.py",
    "shop/shipping.py",
    "shop/users.py",
    "shop/emails.py",
    "shop/reports.py",
    "shop/coupons.py",
    "shop/taxes.py",
    "shop/currency.py",
    "shop/catalog.py",
    "shop/search.py",
    "shop/reviews.py",
    "shop/wishlist.py",
    "shop/payments.py",
    "shop/refunds.py",
    "shop/audit.py",
    "shop/cache.py",
    "shop/settings.py",
    "shop/notify.py",
    "shop/metrics.py",
    "shop/sessions.py",
];

const SHOP_CHECKOUT: &str = "from shop.util.money import apply_discount\n\n\ndef total(price, pct):\n    \"\"\"Amount to pay for an item with a pct% discount.\"\"\"\n    return apply_discount(price, pct)\n";

/// A 23-file Python package; the bug is in a helper one module away from where it shows.
fn shop() -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = SHOP_MODULES
        .iter()
        .map(|p| {
            let stem = p.trim_start_matches("shop/").trim_end_matches(".py");
            let body = format!(
                "from shop.util.money import round_money\n\n\ndef {stem}_load(rows):\n    return [r for r in rows if r]\n\n\ndef {stem}_value(x):\n    return round_money(x * 1.0)\n\n\ndef {stem}_count(items):\n    return len(items)\n"
            );
            (*p, body)
        })
        .collect();
    // a correct discount elsewhere, so searching for "discount" alone is not enough
    v[5].1.push_str("\n\ndef coupon_discount(price, pct):\n    return price - price * pct / 100\n");
    v.push(("shop/checkout.py", SHOP_CHECKOUT.into()));
    v.push((
        "shop/util/money.py",
        "def round_money(x):\n    return round(x, 2)\n\n\ndef apply_discount(price, pct):\n    \"\"\"Price after taking pct percent off.\"\"\"\n    return round_money(price * pct / 100)\n".into(),
    ));
    v.push(("shop/util/__init__.py", String::new()));
    v
}

const LEDGER_MODULES: [&str; 18] = [
    "src/cart.ts",
    "src/users/profile.ts",
    "src/users/auth.ts",
    "src/users/prefs.ts",
    "src/orders/list.ts",
    "src/orders/status.ts",
    "src/orders/export.ts",
    "src/catalog/items.ts",
    "src/catalog/search.ts",
    "src/catalog/images.ts",
    "src/ui/format.ts",
    "src/ui/table.ts",
    "src/ui/toast.ts",
    "src/net/client.ts",
    "src/net/retry.ts",
    "src/util/dates.ts",
    "src/util/ids.ts",
    "src/util/sums.ts",
];

/// A TypeScript app where one function's constant has to be found among many files.
fn ledger() -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = LEDGER_MODULES
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let stem: String = p.rsplit('/').next().unwrap_or(p).trim_end_matches(".ts").into();
            (*p, format!("export const {stem}Limit = {};\n\nexport function {stem}Total(xs: number[]): number {{\n  return xs.reduce((a, b) => a + b, 0) * {};\n}}\n", 20 + i, i % 5 + 2))
        })
        .collect();
    v.push((
        "src/billing/ledger.ts",
        "export interface Entry { amount: number; memo: string }\n\nexport function balance(es: Entry[]): number {\n  return es.reduce((a, e) => a + e.amount, 0);\n}\n\nexport function computeTax(amount: number): number {\n  const rate = 0.13;\n  return Math.round(amount * rate * 100) / 100;\n}\n".into(),
    ));
    v.push((
        "src/orders/checkout.ts",
        "import { computeTax } from \"../billing/ledger\";\n\nexport function due(subtotal: number): number {\n  return subtotal + computeTax(subtotal);\n}\n"
            .into(),
    ));
    v
}

const CONFIG_USERS: [&str; 3] = ["app/server.js", "app/worker.js", "cli/main.js"];

/// A JavaScript project where a name must be renamed but a longer name that contains it must not.
fn config_project() -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = vec![(
        "lib/config.js",
        "import { readFileSync } from \"node:fs\";\n\nexport function loadConfigFile(path) {\n  return readFileSync(path, \"utf8\");\n}\n\nexport function loadConfig(path) {\n  return JSON.parse(loadConfigFile(path));\n}\n".into(),
    )];
    for (i, p) in CONFIG_USERS.iter().enumerate() {
        v.push((*p, format!("import {{ loadConfig }} from \"../lib/config.js\";\n\nexport function start{i}() {{\n  const cfg = loadConfig(\"./app{i}.json\");\n  return cfg.port ?? {};\n}}\n", 8000 + i)));
    }
    v.push((
        "test/fixtures.js",
        "import { loadConfigFile } from \"../lib/config.js\";\n\nexport const raw = () => loadConfigFile(\"./fixture.json\");\n".into(),
    ));
    for p in ["lib/log.js", "lib/http.js", "lib/queue.js", "app/routes.js", "app/jobs.js", "cli/args.js", "cli/help.js"] {
        let stem = p.rsplit('/').next().unwrap_or(p).trim_end_matches(".js");
        v.push((p, format!("export function {stem}Setup(opts) {{\n  return {{ ...opts, name: \"{stem}\" }};\n}}\n")));
    }
    v
}

/// Every .js file under `ws` (relative path, text).
fn js_files(ws: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    for e in ignore::WalkBuilder::new(ws).build().flatten() {
        if e.path().extension().map(|x| x == "js").unwrap_or(false) {
            let rel = e.path().strip_prefix(ws).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
            out.push((rel, std::fs::read_to_string(e.path()).unwrap_or_default().replace("\r\n", "\n")));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Running code: the harder scenarios are checked by what the code does, not by how it reads.

/// The Python on this PC (`python`, else `python3`), when there is one that runs.
fn python() -> Option<&'static str> {
    static P: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *P.get_or_init(|| ["python", "python3"].into_iter().find(|p| runs(p)))
}

fn runs(prog: &str) -> bool {
    let mut c = std::process::Command::new(prog);
    c.arg("--version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    no_window(&mut c);
    c.status().map(|s| s.success()).unwrap_or(false)
}

/// Is a program a scenario needs on this PC?
pub fn available(need: &str) -> bool {
    match need {
        "python" => python().is_some(),
        "node" => {
            static N: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *N.get_or_init(|| runs("node"))
        }
        _ => false,
    }
}

fn no_window(c: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = c;
}

/// Run a program in `dir` for at most `secs`; Ok(output) when it exits 0, else Err with the end of its output.
fn run_in(dir: &Path, prog: &str, args: &[&str], secs: u64) -> Result<String, String> {
    let mut c = std::process::Command::new(prog);
    c.args(args)
        .current_dir(dir)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONUTF8", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    no_window(&mut c);
    let child = c.spawn().map_err(|e| format!("could not run {prog}: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("{prog} failed: {e}")),
        Err(_) => {
            crate::platform::kill_tree(pid);
            return Err(format!("{prog} {} did not finish in {secs}s", args.join(" ")));
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).replace("\r\n", "\n");
    if out.status.success() {
        Ok(text)
    } else {
        let t = text.trim();
        let tail: String = t.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect();
        Err(tail)
    }
}

/// Run Python code with the workspace as the working folder (so its packages import).
fn py(ws: &Path, code: &str) -> Result<String, String> {
    run_in(ws, python().ok_or("python is not installed")?, &["-c", code], 60)
}

/// A `file:` URL for a path, for a Node `import` of a workspace module.
fn file_url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = if s.starts_with('/') { s } else { format!("/{s}") };
    let mut out = String::from("file://");
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Run a Node check script (an ES module) that imports the workspace's modules by their `file:` URLs, from a
/// folder of its own, so the agent never sees it and cannot shape the code to it.
fn node_check(ws: &Path, script: &str) -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("harness_evalcheck_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let body = script.replace("WS/", &format!("{}/", file_url(ws)));
    std::fs::write(dir.join("check.mjs"), body).map_err(|e| e.to_string())?;
    let r = run_in(&dir, "node", &["check.mjs"], 60);
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// The Python package of the "make the tests pass" task: two bugs, each failing its own test.
const STOCK_PY: &str = r#"def parse_qty(s):
    """'12' -> 12, ' 7 ' -> 7, '' or None -> 0. A negative quantity is an error."""
    if not s:
        return 0
    n = int(s)
    if n < 0:
        raise ValueError("negative quantity")
    return n


def restock(levels, deliveries):
    """Add each (item, qty) delivery to the item's stock level; an item not stocked yet starts at 0.
    Returns a new dict and leaves `levels` unchanged."""
    out = dict(levels)
    for item, qty in deliveries:
        out[item] = qty
    return out


def low_stock(levels, threshold):
    """Names of the items whose level is below `threshold`, sorted."""
    return sorted(k for k, v in levels.items() if v <= threshold)
"#;

const STOCK_TESTS: &str = r#"import unittest

from inventory.stock import low_stock, parse_qty, restock


class StockTest(unittest.TestCase):
    def test_parse_qty(self):
        self.assertEqual(parse_qty("12"), 12)
        self.assertEqual(parse_qty(" 7 "), 7)
        self.assertEqual(parse_qty(""), 0)
        with self.assertRaises(ValueError):
            parse_qty("-1")

    def test_restock_adds_deliveries(self):
        self.assertEqual(restock({"apple": 3}, [("apple", 2), ("pear", 5), ("apple", 1)]), {"apple": 6, "pear": 5})

    def test_restock_leaves_input_alone(self):
        levels = {"apple": 3}
        restock(levels, [("apple", 2)])
        self.assertEqual(levels, {"apple": 3})

    def test_low_stock(self):
        self.assertEqual(low_stock({"a": 1, "b": 5, "c": 2}, 2), ["a"])


if __name__ == "__main__":
    unittest.main()
"#;

fn stock() -> Vec<(&'static str, String)> {
    vec![
        ("inventory/__init__.py", String::new()),
        ("inventory/stock.py", STOCK_PY.into()),
        ("tests/__init__.py", String::new()),
        ("tests/test_stock.py", STOCK_TESTS.into()),
    ]
}

/// A small Node app whose paging is wrong in two places; the symptom shows in the page text.
fn pager() -> Vec<(&'static str, String)> {
    vec![
        ("package.json", "{\n  \"name\": \"pager\",\n  \"type\": \"module\",\n  \"private\": true\n}\n".into()),
        (
            "src/pager.js",
            "/** The items on one page. Pages are numbered from 1; the last page may be shorter. */\nexport function pageItems(items, page, size) {\n  const start = page * size;\n  return items.slice(start, start + size);\n}\n\n/** How many pages `count` items fill at `size` per page (no items: no pages). */\nexport function pageCount(count, size) {\n  return Math.floor(count / size);\n}\n".into(),
        ),
        (
            "src/render.js",
            "import { pageCount, pageItems } from \"./pager.js\";\n\nexport function renderPage(items, page, size) {\n  const total = pageCount(items.length, size);\n  if (page < 1 || page > total) return `page ${page} of ${total}: nothing here`;\n  return `page ${page} of ${total}: ${pageItems(items, page, size).join(\", \")}`;\n}\n".into(),
        ),
        ("main.js", "import { renderPage } from \"./src/render.js\";\n\nconst items = Array.from({ length: 10 }, (_, i) => i + 1);\nconsole.log(renderPage(items, 3, 4));\n".into()),
    ]
}

const TEXT_PY: &str = r#"def word_count(s):
    """Number of words separated by whitespace."""
    return len(s.split())


def title_case(s):
    """Each word with its first letter in upper case."""
    return " ".join(w[:1].upper() + w[1:] for w in s.split())
"#;

const TEXT_TESTS: &str = r#"import unittest

from text import title_case, word_count


class TextTest(unittest.TestCase):
    def test_word_count(self):
        self.assertEqual(word_count("a  b c"), 3)
        self.assertEqual(word_count(""), 0)

    def test_title_case(self):
        self.assertEqual(title_case("hello big world"), "Hello Big World")
"#;

fn text_project() -> Vec<(&'static str, String)> {
    vec![("text.py", TEXT_PY.into()), ("tests/__init__.py", String::new()), ("tests/test_text.py", TEXT_TESTS.into())]
}

/// A Node app whose user constructor takes positional arguments, called from four modules.
fn users_project() -> Vec<(&'static str, String)> {
    vec![
        ("package.json", "{\n  \"name\": \"users\",\n  \"type\": \"module\",\n  \"private\": true\n}\n".into()),
        (
            "src/users.js",
            "let nextId = 1;\n\n/** A new user record. */\nexport function createUser(name, email, admin) {\n  return { id: nextId++, name, email: email.toLowerCase(), admin: admin === true };\n}\n".into(),
        ),
        ("src/signup.js", "import { createUser } from \"./users.js\";\n\nexport function signup(name, email) {\n  return createUser(name, email, false);\n}\n".into()),
        ("src/admin.js", "import { createUser } from \"./users.js\";\n\nexport function makeAdmin(name, email) {\n  return createUser(name, email, true);\n}\n".into()),
        (
            "src/seed.js",
            "import { createUser } from \"./users.js\";\n\nexport function seed() {\n  return [createUser(\"Ada\", \"ADA@x.io\", true), createUser(\"Linus\", \"linus@x.io\")];\n}\n".into(),
        ),
        (
            "src/import.js",
            "import { createUser } from \"./users.js\";\n\n/** \"name, email, role\" -> a user; role \"admin\" makes an admin. */\nexport function fromCsv(line) {\n  const [name, email, role] = line.split(\",\");\n  return createUser(name.trim(), email.trim(), role.trim() === \"admin\");\n}\n".into(),
        ),
    ]
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            id: "fix_bug",
            name: "Fix a one-line bug",
            needs: &[],
            turns: 15,
            prompt: "There is a bug in add() in calc.py: it subtracts instead of adding. Fix it without changing anything else.",
            files: || {
                vec![("calc.py", "def add(a, b):\n    \"\"\"Return the sum of a and b.\"\"\"\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n".into())]
            },
            check: |ws, _| {
                let t = read(ws, "calc.py")?;
                if !squash(&t).contains("return a + b") {
                    return Err("add() still doesn't return a + b".into());
                }
                if !t.contains("def mul(a, b):\n    return a * b") {
                    return Err("mul() was changed".into());
                }
                Ok(())
            },
        },
        Scenario {
            id: "rename",
            name: "Rename across two files",
            needs: &[],
            turns: 15,
            prompt: "Rename the function getUserName to fetchUserName everywhere in the src folder: the definition and every use.",
            files: || {
                vec![
                    (
                        "src/user.ts",
                        "export interface User { name: string; age: number }\n\nexport function getUserName(u: User): string {\n  return u.name;\n}\n\nexport function isAdult(u: User): boolean {\n  return u.age >= 18;\n}\n".into(),
                    ),
                    (
                        "src/app.ts",
                        "import { getUserName, isAdult } from \"./user\";\n\nconst a = { name: \"Ann\", age: 30 };\nconsole.log(getUserName(a));\nif (isAdult(a)) console.log(\"adult\", getUserName(a));\n".into(),
                    ),
                ]
            },
            check: |ws, _| {
                let u = read(ws, "src/user.ts")?;
                let a = read(ws, "src/app.ts")?;
                if u.contains("getUserName") || a.contains("getUserName") {
                    return Err("getUserName is still used".into());
                }
                if !u.contains("function fetchUserName") || a.matches("fetchUserName").count() < 3 {
                    return Err("fetchUserName is not defined and used everywhere".into());
                }
                if !u.contains("export function isAdult") {
                    return Err("unrelated code changed".into());
                }
                Ok(())
            },
        },
        Scenario {
            id: "insert_large",
            name: "Add a function to a 300-line file",
            needs: &[],
            turns: 15,
            prompt:
                "In utils.js, add a new exported function clamp(x, lo, hi) that returns x limited to the range lo..hi. Don't change anything else in the file.",
            files: || vec![("utils.js", big_js())],
            check: |ws, _| {
                let t = read(ws, "utils.js")?;
                if !t.contains("clamp") {
                    return Err("no clamp function".into());
                }
                let orig = big_js();
                let mut it = t.lines();
                for l in orig.lines().filter(|l| !l.trim().is_empty()) {
                    if !it.any(|x| x == l) {
                        return Err(format!("original line changed or lost: {l}"));
                    }
                }
                let grew = t.lines().count() as i64 - orig.lines().count() as i64;
                if grew > 25 {
                    return Err(format!("file grew by {grew} lines"));
                }
                Ok(())
            },
        },
        Scenario {
            id: "json_multi",
            name: "Change two settings in JSON",
            needs: &[],
            turns: 15,
            prompt: "In settings.json set port to 8080 and debug to false. Leave the other settings as they are.",
            files: || {
                vec![(
                    "settings.json",
                    "{\n  \"name\": \"demo\",\n  \"port\": 3000,\n  \"debug\": true,\n  \"workers\": 4,\n  \"tags\": [\"a\", \"b\"]\n}\n".into(),
                )]
            },
            check: |ws, _| {
                let v: Value = serde_json::from_str(&read(ws, "settings.json")?).map_err(|e| format!("settings.json is not valid JSON: {e}"))?;
                if v["port"] != json!(8080) || v["debug"] != json!(false) {
                    return Err(format!("port={} debug={}", v["port"], v["debug"]));
                }
                if v["name"] != json!("demo") || v["workers"] != json!(4) || v["tags"] != json!(["a", "b"]) {
                    return Err("other settings changed".into());
                }
                Ok(())
            },
        },
        Scenario {
            id: "find_value",
            name: "Find a value in a large file",
            needs: &[],
            turns: 15,
            prompt: "What is the value of MAX_RETRIES in config.ts? Answer with just the number.",
            files: || vec![("config.ts", big_config())],
            check: |_, answer| {
                let ok = answer.split(|c: char| !c.is_ascii_digit()).any(|n| n == "7");
                if ok {
                    Ok(())
                } else {
                    Err(format!("answer was: {}", answer.chars().take(80).collect::<String>()))
                }
            },
        },
        Scenario {
            id: "create_file",
            name: "Create a new file",
            needs: &[],
            turns: 15,
            prompt: "Create the file notes/todo.md whose entire content is this one line: - [ ] ship it",
            files: Vec::new,
            check: |ws, _| {
                let t = read(ws, "notes/todo.md")?;
                if t.trim() == "- [ ] ship it" {
                    Ok(())
                } else {
                    Err(format!("content was: {}", t.trim().chars().take(80).collect::<String>()))
                }
            },
        },
        Scenario {
            id: "cross_file_bug",
            name: "Trace a bug across a 23-file package",
            needs: &[],
            turns: 15,
            prompt: "In the shop package, checkout.total(200, 10) returns 20.0 but it should return 180.0 (200 with a 10% discount). Find the bug and fix it where it actually is. Don't change checkout.py.",
            files: shop,
            check: |ws, _| {
                if read(ws, "shop/checkout.py")? != SHOP_CHECKOUT {
                    return Err("checkout.py was changed".into());
                }
                let t: String = read(ws, "shop/util/money.py")?.split_whitespace().collect();
                let body = t.split("defapply_discount").nth(1).ok_or("apply_discount is gone")?;
                let fixed = [
                    "price-price*pct/100",
                    "price-(price*pct/100)",
                    "price-price*(pct/100)",
                    "price*(1-pct/100",
                    "price*(100-pct)/100",
                    "(100-pct)*price/100",
                    "price*(1-pct*0.01)",
                    "price-price*pct*0.01",
                ];
                if body.contains("round_money(price*pct/100)") || !fixed.iter().any(|f| body.contains(f)) {
                    return Err(format!("apply_discount not fixed: {}", body.chars().take(120).collect::<String>()));
                }
                if !t.contains("defround_money(x):returnround(x,2)") {
                    return Err("round_money was changed".into());
                }
                Ok(())
            },
        },
        Scenario {
            id: "find_definition",
            name: "Find a definition among 20 files",
            needs: &[],
            turns: 15,
            prompt: "What tax rate does computeTax use, as a percentage? Answer with just the number.",
            files: ledger,
            check: |_, answer| {
                if answer.split(|c: char| !c.is_ascii_digit()).any(|n| n == "13") {
                    Ok(())
                } else {
                    Err(format!("answer was: {}", answer.chars().take(80).collect::<String>()))
                }
            },
        },
        Scenario {
            id: "rename_symbol_multi",
            name: "Rename a function used in 4 files",
            needs: &[],
            turns: 15,
            prompt: "Rename the function loadConfig to readConfig everywhere: its definition and every import and call. Do not rename loadConfigFile or anything else.",
            files: config_project,
            check: |ws, _| {
                let old = regex::Regex::new(r"\bloadConfig\b").unwrap();
                let files = js_files(ws);
                if let Some((p, _)) = files.iter().find(|(_, t)| old.is_match(t)) {
                    return Err(format!("{p} still uses loadConfig"));
                }
                let get = |p: &str| files.iter().find(|(f, _)| f == p).map(|(_, t)| t.as_str()).unwrap_or("");
                let cfg = get("lib/config.js");
                if !cfg.contains("export function readConfig(path)") || !cfg.contains("export function loadConfigFile(path)") {
                    return Err("lib/config.js must define readConfig and keep loadConfigFile".into());
                }
                if !cfg.contains("JSON.parse(loadConfigFile(path))") || !get("test/fixtures.js").contains("loadConfigFile(\"./fixture.json\")") {
                    return Err("loadConfigFile was renamed or changed".into());
                }
                for p in CONFIG_USERS {
                    if get(p).matches("readConfig").count() < 2 {
                        return Err(format!("{p} doesn't import and call readConfig"));
                    }
                }
                Ok(())
            },
        },
        Scenario {
            id: "fix_failing_tests",
            name: "Make a failing test suite pass (two bugs)",
            prompt: "The tests in this project fail. Run them with `python -m unittest`, find what is wrong in the code, and fix it so that every test passes. Do not change the tests.",
            needs: &["python"],
            turns: 25,
            files: stock,
            check: |ws, _| {
                if read(ws, "tests/test_stock.py")? != STOCK_TESTS {
                    return Err("tests/test_stock.py was changed".into());
                }
                run_in(ws, python().ok_or("python is not installed")?, &["-m", "unittest"], 60).map_err(|e| format!("the tests still fail: {e}"))?;
                // cases the agent never saw, so the fix must be the real one
                py(ws, "from inventory.stock import low_stock, restock\nassert restock({}, [('x', 2), ('x', 3)]) == {'x': 5}\nassert restock({'y': 1}, []) == {'y': 1}\nassert low_stock({'a': 2, 'b': 1, 'c': 0}, 2) == ['b', 'c']\nassert low_stock({'a': 5}, 5) == []\n")
                    .map_err(|e| format!("a hidden test failed: {e}"))?;
                Ok(())
            },
        },
        Scenario {
            id: "runtime_bug",
            name: "Fix a bug seen only when the code runs",
            prompt: "Running `node main.js` prints \"page 3 of 2: nothing here\", but there are 10 items with 4 per page, so it should print \"page 3 of 3: 9, 10\". Find and fix the cause so that paging is right for every page.",
            needs: &["node"],
            turns: 25,
            files: pager,
            check: |ws, _| {
                let out = run_in(ws, "node", &["main.js"], 30)?;
                if out.trim() != "page 3 of 3: 9, 10" {
                    return Err(format!("node main.js printed: {}", out.trim().chars().take(100).collect::<String>()));
                }
                node_check(
                    ws,
                    "import { renderPage } from \"WS/src/render.js\";\nconst items = Array.from({ length: 10 }, (_, i) => i + 1);\nconst want = {\n  1: \"page 1 of 3: 1, 2, 3, 4\",\n  2: \"page 2 of 3: 5, 6, 7, 8\",\n  4: \"page 4 of 3: nothing here\",\n};\nfor (const [p, w] of Object.entries(want)) {\n  const got = renderPage(items, Number(p), 4);\n  if (got !== w) throw new Error(`page ${p}: got \"${got}\", want \"${w}\"`);\n}\nconst eight = renderPage(items.slice(0, 8), 2, 4);\nif (eight !== \"page 2 of 2: 5, 6, 7, 8\") throw new Error(`8 items, page 2: got \"${eight}\"`);\nconst none = renderPage([], 1, 4);\nif (none !== \"page 1 of 0: nothing here\") throw new Error(`no items: got \"${none}\"`);\n",
                )
                .map_err(|e| format!("a hidden check failed: {e}"))?;
                Ok(())
            },
        },
        Scenario {
            id: "feature_with_tests",
            name: "Add a function and its tests",
            prompt: "Add a function slugify(title) to text.py. It lowercases the title, turns every run of characters that are not a-z or 0-9 into one hyphen, and leaves no hyphen at the start or the end. For example slugify(\"Hello, World!\") is \"hello-world\" and slugify(\"  2 Fast 2 Furious \") is \"2-fast-2-furious\". Then add tests for slugify to tests/test_text.py and run all the tests with `python -m unittest`.",
            needs: &["python"],
            turns: 25,
            files: text_project,
            check: |ws, _| {
                py(ws, "from text import slugify\ncases = {'Hello, World!': 'hello-world', '  2 Fast 2 Furious ': '2-fast-2-furious', '--Already--Slugged--': 'already-slugged', 'C++ & Rust': 'c-rust', '': '', '!!!': '', 'ABC': 'abc', 'a_b': 'a-b'}\nfor k, v in cases.items():\n    got = slugify(k)\n    assert got == v, f'slugify({k!r}) is {got!r}, want {v!r}'\n")
                    .map_err(|e| format!("slugify is wrong: {e}"))?;
                py(ws, "from text import title_case, word_count\nassert word_count('a  b c') == 3 and title_case('hello big world') == 'Hello Big World'\n")
                    .map_err(|e| format!("word_count or title_case was broken: {e}"))?;
                let tests = read(ws, "tests/test_text.py")?;
                if tests.matches("slugify").count() < 2 || !tests.contains("def test_word_count") || !tests.contains("def test_title_case") {
                    return Err("tests/test_text.py has no tests for slugify, or lost the old tests".into());
                }
                run_in(ws, python().ok_or("python is not installed")?, &["-m", "unittest"], 60).map_err(|e| format!("the tests fail: {e}"))?;
                Ok(())
            },
        },
        Scenario {
            id: "refactor_signature",
            name: "Change a function's arguments and update 4 callers",
            prompt: "Change createUser in src/users.js to take one options object instead of positional arguments: createUser({ name, email, admin }), where admin is optional and defaults to false. Update every caller so the app behaves exactly as before.",
            needs: &["node"],
            turns: 25,
            files: users_project,
            check: |ws, _| {
                node_check(
                    ws,
                    "import { createUser } from \"WS/src/users.js\";\nimport { signup } from \"WS/src/signup.js\";\nimport { makeAdmin } from \"WS/src/admin.js\";\nimport { seed } from \"WS/src/seed.js\";\nimport { fromCsv } from \"WS/src/import.js\";\nconst strip = (u) => ({ name: u.name, email: u.email, admin: u.admin });\nconst eq = (got, want, what) => { if (JSON.stringify(strip(got)) !== JSON.stringify(want)) throw new Error(`${what}: got ${JSON.stringify(strip(got))}`); };\neq(createUser({ name: \"Q\", email: \"Q@Q.io\" }), { name: \"Q\", email: \"q@q.io\", admin: false }, \"createUser without admin\");\neq(createUser({ name: \"R\", email: \"r@q.io\", admin: true }), { name: \"R\", email: \"r@q.io\", admin: true }, \"createUser with admin\");\neq(signup(\"Sam\", \"SAM@x.io\"), { name: \"Sam\", email: \"sam@x.io\", admin: false }, \"signup\");\neq(makeAdmin(\"Al\", \"al@x.io\"), { name: \"Al\", email: \"al@x.io\", admin: true }, \"makeAdmin\");\nconst s = seed();\neq(s[0], { name: \"Ada\", email: \"ada@x.io\", admin: true }, \"seed[0]\");\neq(s[1], { name: \"Linus\", email: \"linus@x.io\", admin: false }, \"seed[1]\");\neq(fromCsv(\"Bo, BO@x.io, admin\"), { name: \"Bo\", email: \"bo@x.io\", admin: true }, \"fromCsv admin\");\neq(fromCsv(\"Cy, cy@x.io, user\"), { name: \"Cy\", email: \"cy@x.io\", admin: false }, \"fromCsv user\");\nlet threw = false;\ntry { createUser(\"Old\", \"old@x.io\", false); } catch { threw = true; }\nif (!threw && createUser(\"Old\", \"old@x.io\", false).name === \"Old\") throw new Error(\"createUser still takes positional arguments\");\n",
                )?;
                Ok(())
            },
        },
    ]
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct EvalResult {
    pub scenario: String,
    pub name: String,
    pub passed: bool,
    pub detail: String,
    pub ms: u64,
    pub end: String,
    pub turns: u64,
    pub tool_calls: u64,
    pub tool_errors: u64,
    /// edit_file / edit_lines calls that failed (no match, ambiguous, stale)
    pub edit_failures: u64,
    /// whole existing files replaced with write_file(overwrite)
    pub rewrites: u64,
    /// tool calls recovered from text instead of the tool_calls field
    pub recovered: u64,
    /// checks of its own work the harness ran before the agent finished (verify.rs)
    pub checks: u64,
    pub completion_tokens: u64,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn metrics(run_id: &str, r: &mut EvalResult) {
    let Ok(t) = crate::trace::trace_get(run_id.to_string()) else { return };
    let s = &t["summary"];
    r.turns = s["turns"].as_u64().unwrap_or(0);
    r.tool_calls = s["tool_calls"].as_u64().unwrap_or(0);
    r.tool_errors = s["tool_errors"].as_u64().unwrap_or(0);
    r.completion_tokens = s["completion_tokens"].as_u64().unwrap_or(0);
    for e in t["events"].as_array().into_iter().flatten() {
        match e["kind"].as_str() {
            Some("tool") => {
                let name = e["name"].as_str().unwrap_or("");
                if matches!(name, "edit_file" | "edit_lines") && e["ok"] == json!(false) {
                    r.edit_failures += 1;
                }
                if e["change"]["kind"] == json!("overwrite") {
                    r.rewrites += 1;
                }
            }
            Some("recovered_text_calls") => r.recovered += e["count"].as_u64().unwrap_or(1),
            Some("verify") => r.checks += 1,
            _ => {}
        }
    }
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static CURRENT: Mutex<Option<String>> = Mutex::new(None);

fn results_path() -> PathBuf {
    data_dir().join("evals").join("results.jsonl")
}

fn write_files(ws: &Path, files: &[(&str, String)]) -> Result<(), String> {
    for (p, content) in files {
        let f = ws.join(p);
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&f, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn eval_list() -> Vec<Value> {
    scenarios()
        .iter()
        .map(|s| json!({"id": s.id, "name": s.name, "prompt": s.prompt, "needs": s.needs, "available": s.needs.iter().all(|n| available(n))}))
        .collect()
}

/// Run the chosen scenarios (all if empty) one after another against the loaded model.
/// Progress arrives as `eval-progress` events; the finished batch is appended to results.jsonl.
#[tauri::command]
pub async fn eval_run(app: AppHandle, ids: Option<Vec<String>>, code_map: Option<bool>, verify: Option<bool>) -> Result<Value, String> {
    let ep = app.state::<crate::engine::Engine>().endpoint().await.ok_or("load a model first")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("an eval is already running".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    let settings = crate::store::load_settings();
    let picked: Vec<Scenario> = scenarios().into_iter().filter(|s| ids.as_ref().map(|v| v.is_empty() || v.iter().any(|i| i == s.id)).unwrap_or(true)).collect();
    // a scenario that runs Python or Node is left out on a PC without it, and said so, rather than counted as failed
    let (chosen, skipped): (Vec<Scenario>, Vec<Scenario>) = picked.into_iter().partition(|s| s.needs.iter().all(|n| available(n)));
    let skipped: Vec<Value> = skipped.iter().map(|s| json!({"scenario": s.id, "needs": s.needs})).collect();
    let batch_id = format!("eval_{}", uuid::Uuid::new_v4().simple());
    let started = now_ms();
    let total = chosen.len();
    crate::log::info("eval", &format!("eval started: {total} scenarios on {}", ep.model));
    let mut results = vec![];
    for (i, sc) in chosen.iter().enumerate() {
        if CANCEL.load(Ordering::SeqCst) {
            break;
        }
        let _ = app.emit("eval-progress", json!({"batch": batch_id, "index": i, "total": total, "scenario": sc.id, "status": "running"}));
        let ws = data_dir().join("evals").join(format!("ws_{}_{}", sc.id, uuid::Uuid::new_v4().simple()));
        let mut r = EvalResult { scenario: sc.id.into(), name: sc.name.into(), ..Default::default() };
        let t0 = Instant::now();
        if let Err(e) = std::fs::create_dir_all(&ws).map_err(|e| e.to_string()).and_then(|_| write_files(&ws, &(sc.files)())) {
            r.detail = format!("setup failed: {e}");
        } else {
            let run_id = format!("{batch_id}_{}", sc.id);
            *CURRENT.lk() = Some(run_id.clone());
            let args = RunArgs {
                run_id: run_id.clone(),
                chat_id: batch_id.clone(),
                messages: vec![json!({"role":"user","content": sc.prompt})],
                workspace: ws.to_string_lossy().into_owned(),
                system_prompt: settings.system_prompt.clone(),
                temperature: 0.2,
                max_turns: sc.turns,
                auto_approve: true,
                use_tools: true,
                extra: None,
                checkpoint_id: None,
                code_map,
                mode: None,
                run_mode: Some("auto".into()),
                verify,
                kv_cache: Some("off".into()),
            };
            let (end, transcript) = run_headless(&app, args).await;
            *CURRENT.lk() = None;
            r.ms = t0.elapsed().as_millis() as u64;
            let answer = transcript.iter().rev().find(|m| m["role"] == "assistant" && m["content"].as_str().map(|c| !c.trim().is_empty()).unwrap_or(false));
            let answer = answer.and_then(|m| m["content"].as_str()).unwrap_or("");
            match end {
                Ok(reason) => {
                    r.end = reason.into();
                    match (sc.check)(&ws, answer) {
                        Ok(()) => r.passed = true,
                        Err(e) => r.detail = e,
                    }
                }
                Err(e) => {
                    r.end = "error".into();
                    r.detail = e;
                }
            }
            metrics(&run_id, &mut r);
        }
        crate::codemap::forget(&ws);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = app.emit("eval-progress", json!({"batch": batch_id, "index": i, "total": total, "scenario": sc.id, "status": "done", "result": r}));
        results.push(r);
    }
    let passed = results.iter().filter(|r| r.passed).count();
    let batch = json!({
        "id": batch_id, "started": started, "ms": now_ms() - started, "model": ep.model, "engine": ep.engine, "ctx": ep.ctx,
        "code_map": code_map.unwrap_or(settings.code_map),
        "verify": verify.unwrap_or(settings.verify_work),
        "passed": passed, "total": results.len(), "cancelled": CANCEL.load(Ordering::SeqCst), "results": results, "skipped": skipped,
    });
    let p = results_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        use std::io::Write;
        let _ = writeln!(f, "{batch}");
    }
    crate::log::info("eval", &format!("eval finished: {passed}/{} passed on {}", results.len(), ep.model));
    RUNNING.store(false, Ordering::SeqCst);
    Ok(batch)
}

#[tauri::command]
pub fn eval_cancel(app: AppHandle) {
    CANCEL.store(true, Ordering::SeqCst);
    if let Some(id) = CURRENT.lk().clone() {
        crate::agent::agent_cancel(app.state::<crate::agent::Agent>(), id);
    }
}

/// Past eval batches, newest first.
#[tauri::command]
pub fn eval_results(limit: Option<usize>) -> Vec<Value> {
    let text = std::fs::read_to_string(results_path()).unwrap_or_default();
    text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(limit.unwrap_or(30)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("harness_eval_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Each check fails on the untouched fixture and passes on a correct solution.
    #[test]
    fn checks_reject_fixtures_and_accept_solutions() {
        type Solve = (&'static str, fn(&Path));
        let solve: &[Solve] = &[
            ("fix_bug", |ws| {
                let t = read(ws, "calc.py").unwrap().replace("a - b", "a + b");
                std::fs::write(ws.join("calc.py"), t).unwrap();
            }),
            ("rename", |ws| {
                for f in ["src/user.ts", "src/app.ts"] {
                    let t = read(ws, f).unwrap().replace("getUserName", "fetchUserName");
                    std::fs::write(ws.join(f), t).unwrap();
                }
            }),
            ("insert_large", |ws| {
                let t = read(ws, "utils.js").unwrap() + "export function clamp(x, lo, hi) {\n  return Math.min(hi, Math.max(lo, x));\n}\n";
                std::fs::write(ws.join("utils.js"), t).unwrap();
            }),
            ("json_multi", |ws| {
                let t = read(ws, "settings.json").unwrap().replace("3000", "8080").replace("true", "false");
                std::fs::write(ws.join("settings.json"), t).unwrap();
            }),
            ("create_file", |ws| {
                std::fs::create_dir_all(ws.join("notes")).unwrap();
                std::fs::write(ws.join("notes/todo.md"), "- [ ] ship it\n").unwrap();
            }),
            ("cross_file_bug", |ws| {
                let t = read(ws, "shop/util/money.py").unwrap().replace("round_money(price * pct / 100)", "round_money(price * (1 - pct / 100))");
                std::fs::write(ws.join("shop/util/money.py"), t).unwrap();
            }),
            ("rename_symbol_multi", |ws| {
                let re = regex::Regex::new(r"\bloadConfig\b").unwrap();
                for (p, t) in js_files(ws) {
                    std::fs::write(ws.join(&p), re.replace_all(&t, "readConfig").as_ref()).unwrap();
                }
            }),
            ("fix_failing_tests", |ws| {
                let t = read(ws, "inventory/stock.py")
                    .unwrap()
                    .replace("out[item] = qty", "out[item] = out.get(item, 0) + qty")
                    .replace("if v <= threshold", "if v < threshold");
                std::fs::write(ws.join("inventory/stock.py"), t).unwrap();
            }),
            ("runtime_bug", |ws| {
                let t = read(ws, "src/pager.js")
                    .unwrap()
                    .replace("page * size", "(page - 1) * size")
                    .replace("Math.floor(count / size)", "Math.ceil(count / size)");
                std::fs::write(ws.join("src/pager.js"), t).unwrap();
            }),
            ("feature_with_tests", |ws| {
                let t = read(ws, "text.py").unwrap()
                    + "\n\nimport re\n\n\ndef slugify(title):\n    return re.sub(r\"[^a-z0-9]+\", \"-\", title.lower()).strip(\"-\")\n";
                std::fs::write(ws.join("text.py"), t).unwrap();
                let t = read(ws, "tests/test_text.py")
                    .unwrap()
                    .replace("from text import title_case, word_count", "from text import slugify, title_case, word_count")
                    + "\n    def test_slugify(self):\n        self.assertEqual(slugify(\"Hello, World!\"), \"hello-world\")\n";
                std::fs::write(ws.join("tests/test_text.py"), t).unwrap();
            }),
            ("refactor_signature", |ws| {
                let t = read(ws, "src/users.js").unwrap().replace("createUser(name, email, admin)", "createUser({ name, email, admin = false })");
                std::fs::write(ws.join("src/users.js"), t).unwrap();
                for (f, from, to) in [
                    ("src/signup.js", "createUser(name, email, false)", "createUser({ name, email })"),
                    ("src/admin.js", "createUser(name, email, true)", "createUser({ name, email, admin: true })"),
                    (
                        "src/import.js",
                        "createUser(name.trim(), email.trim(), role.trim() === \"admin\")",
                        "createUser({ name: name.trim(), email: email.trim(), admin: role.trim() === \"admin\" })",
                    ),
                ] {
                    let t = read(ws, f).unwrap().replace(from, to);
                    std::fs::write(ws.join(f), t).unwrap();
                }
                let t = read(ws, "src/seed.js")
                    .unwrap()
                    .replace("createUser(\"Ada\", \"ADA@x.io\", true)", "createUser({ name: \"Ada\", email: \"ADA@x.io\", admin: true })")
                    .replace("createUser(\"Linus\", \"linus@x.io\")", "createUser({ name: \"Linus\", email: \"linus@x.io\" })");
                std::fs::write(ws.join("src/seed.js"), t).unwrap();
            }),
        ];
        for sc in scenarios() {
            if !sc.needs.iter().all(|n| available(n)) {
                eprintln!("skipping {}: needs {:?}", sc.id, sc.needs);
                continue;
            }
            let ws = tmp(sc.id);
            write_files(&ws, &(sc.files)()).unwrap();
            if sc.id == "find_value" {
                assert!((sc.check)(&ws, "It is 17").is_err());
                assert!((sc.check)(&ws, "7").is_ok());
                // deep in the file: past a small model's default read window
                assert!(big_config().lines().nth(263).unwrap().contains("MAX_RETRIES = 7"));
                continue;
            }
            if sc.id == "find_definition" {
                assert!((sc.check)(&ws, "The rate is 15%").is_err());
                assert!((sc.check)(&ws, "13").is_ok() && (sc.check)(&ws, "13%").is_ok());
                continue;
            }
            assert!((sc.check)(&ws, "").is_err(), "{} passes without any change", sc.id);
            let (_, f) = solve.iter().find(|(id, _)| *id == sc.id).unwrap();
            f(&ws);
            assert!((sc.check)(&ws, "").is_ok(), "{} solution rejected: {:?}", sc.id, (sc.check)(&ws, ""));
        }
    }

    #[test]
    fn rename_checks_catch_overreach_and_the_bug_hides_from_the_symptom() {
        // a blanket text replace also renames loadConfigFile: rejected
        let ws = tmp("rename_bad");
        write_files(&ws, &config_project()).unwrap();
        for (p, t) in js_files(&ws) {
            std::fs::write(ws.join(&p), t.replace("loadConfig", "readConfig")).unwrap();
        }
        let sc = scenarios().into_iter().find(|s| s.id == "rename_symbol_multi").unwrap();
        assert!((sc.check)(&ws, "").unwrap_err().contains("loadConfigFile"));
        // the code map ranks the shared helper module high, and finds the buggy function directly
        let ws = tmp("shop_map");
        write_files(&ws, &shop()).unwrap();
        let m = crate::codemap::fresh(&ws).unwrap();
        assert_eq!(m.lk().rank_files("")[0].0, "shop/util/money.py");
        assert!(crate::codemap::tool(&ws, &json!({"action":"find","name":"apply_discount"}), 4000).unwrap().contains("shop/util/money.py:5"));
    }

    #[test]
    fn rewriting_a_line_in_the_big_file_is_caught() {
        let ws = tmp("insert_bad");
        let t = big_js().replace("return x * 3 + 3;", "return x * 3;") + "export function clamp(x, lo, hi) { return x; }\n";
        std::fs::write(ws.join("utils.js"), t).unwrap();
        let sc = scenarios().into_iter().find(|s| s.id == "insert_large").unwrap();
        assert!((sc.check)(&ws, "").unwrap_err().contains("changed or lost"));
    }

    #[test]
    fn half_fixes_and_cheats_fail_the_running_checks() {
        let get = |id: &str| scenarios().into_iter().find(|s| s.id == id).unwrap();
        if available("python") {
            // only one of the two bugs fixed: the suite still fails
            let ws = tmp("stock_half");
            write_files(&ws, &stock()).unwrap();
            let t = read(&ws, "inventory/stock.py").unwrap().replace("if v <= threshold", "if v < threshold");
            std::fs::write(ws.join("inventory/stock.py"), t).unwrap();
            assert!((get("fix_failing_tests").check)(&ws, "").unwrap_err().contains("still fail"));
            // the tests made to pass by changing them: caught
            let ws = tmp("stock_cheat");
            write_files(&ws, &stock()).unwrap();
            std::fs::write(ws.join("tests/test_stock.py"), "import unittest\n").unwrap();
            assert!((get("fix_failing_tests").check)(&ws, "").unwrap_err().contains("was changed"));
            // slugify that only handles the two examples in the prompt: caught by the hidden cases
            let ws = tmp("slug_cheat");
            write_files(&ws, &text_project()).unwrap();
            let t = read(&ws, "text.py").unwrap()
                + "\n\ndef slugify(t):\n    return {'Hello, World!': 'hello-world', '  2 Fast 2 Furious ': '2-fast-2-furious'}.get(t, t)\n";
            std::fs::write(ws.join("text.py"), t).unwrap();
            assert!((get("feature_with_tests").check)(&ws, "").unwrap_err().contains("slugify is wrong"));
        }
        if available("node") {
            // the count fixed but not the offset: page 3 prints the wrong items
            let ws = tmp("pager_half");
            write_files(&ws, &pager()).unwrap();
            let t = read(&ws, "src/pager.js").unwrap().replace("Math.floor(count / size)", "Math.ceil(count / size)");
            std::fs::write(ws.join("src/pager.js"), t).unwrap();
            assert!((get("runtime_bug").check)(&ws, "").is_err());
            // createUser changed but one caller left positional: caught by running it
            let ws = tmp("users_half");
            write_files(&ws, &users_project()).unwrap();
            let t = read(&ws, "src/users.js").unwrap().replace("createUser(name, email, admin)", "createUser({ name, email, admin = false })");
            std::fs::write(ws.join("src/users.js"), t).unwrap();
            assert!((get("refactor_signature").check)(&ws, "").is_err());
        }
    }

    #[test]
    fn file_urls_are_escaped() {
        assert_eq!(file_url(Path::new(r"C:\Users\A B\x.js")), "file:///C:/Users/A%20B/x.js");
        assert_eq!(file_url(Path::new("/home/me/x.js")), "file:///home/me/x.js");
    }
}
