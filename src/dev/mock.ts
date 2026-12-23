/**
 * Browser preview: a fake backend with realistic sample data, used only by `npm run dev` outside
 * Tauri (for UI work, screenshots and component tests). Never bundled into the app build.
 */
import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Chat, LogEntry, Msg, Settings } from "../api";

let polyJob: import("../api").PolyJob | null = null;
const WS = "D:\\Projects\\demo-app";
const now = Date.now();

const settings: Settings = {
  model_dirs: ["D:\\models"],
  polystrata_dir: "",
  polystrata_data_dir: "",
  kv_disk: "auto",
  kv_disk_dir: "",
  kv_disk_max_gb: 20,
  llama_server: "C:\\llama.cpp\\llama-server.exe",
  workspace: WS,
  ctx: 16384,
  max_turns: 60,
  auto_approve: false,
  temperature: 0.7,
  system_prompt: "You are a helpful assistant running locally.",
  code_map: true,
  verify_work: true,
  engine_overrides: {},
  serve_on_network: false,
  api_key: "",
  poly_port: 8090,
  llama_port: 8081,
  gpu_layers: -1,
  flash_attn: "auto",
  cache_type_k: "q8_0",
  cache_type_v: "q8_0",
  parallel: 0,
  llama_extra_args: "",
  providers: [],
  hf_token: "",
  web_tools: true,
  bg_autorun: true,
  ask_file_edits: false,
  run_mode: "",
  protect_external: true,
  protect_delete: true,
  protect_dotfiles: true,
  protect_mcp: true,
  brave_key: "",
  shell_allow: ["git status", "npm test"],
  shell_deny: [],
  onboarding_done: true,
  shell_max_processes: 512,
  shell_max_memory_mib: 0,
  trusted: [],
  theme: "graphite",
  glass_tint: 55,
  glass_color: "#0a0b0e",
  glass_own_tint: true,
  glass_refract: true,
  liquid_tint: 30,
  recent_workspaces: [WS, "D:\\Projects\\notebooks", "C:\\src\\llama.cpp"],
  model_configs: {},
};

const diff = `--- a/src/utils/format.ts
+++ b/src/utils/format.ts
@@ -12,9 +12,11 @@ export function formatBytes(n: number): string {
   if (n < 1024) return \`\${n} B\`;
   const units = ["KB", "MB", "GB", "TB"];
-  let i = -1;
-  do { n /= 1024; i++; } while (n >= 1024);
-  return n.toFixed(1) + " " + units[i];
+  let i = 0;
+  let v = n / 1024;
+  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
+  return \`\${v.toFixed(v < 10 ? 1 : 0)} \${units[i]}\`;
 }

 export function formatDuration(ms: number): string {
`;

const messages: Msg[] = [
  { role: "user", content: "formatBytes shows \"1024.0 KB\" for 1 MiB. Can you fix it and keep the tests passing?", ui: { checkpoint_id: "cp1" } },
  {
    role: "assistant",
    content: "Let me look at the helper first.",
    tool_calls: [{ id: "t1", type: "function", function: { name: "read_file", arguments: JSON.stringify({ path: "src/utils/format.ts", outline: true }) } }],
    ui: { tok_s: 38.4, tokens: 41, prompt_tokens: 3120, cache_n: 0, prompt_ms: 1480 },
  },
  {
    role: "assistant", content: "",
    tool_calls: [{ id: "t0", type: "function", function: { name: "update_plan", arguments: "{}" } }],
  },
  {
    role: "tool", tool_call_id: "t0", name: "update_plan", content: "Plan updated",
    ui: { ok: true, ms: 0, plan: [
      { step: "Read formatBytes", status: "done" },
      { step: "Fix the unit loop", status: "done" },
      { step: "Run the format tests", status: "in_progress" },
      { step: "Summarise the change", status: "pending" },
    ] },
  },
  { role: "tool", tool_call_id: "t1", name: "read_file", content: "src/utils/format.ts · outline · 48 lines · version 3f9a2c1b\n   11\texport function formatBytes(n: number): string {\n   23\texport function formatDuration(ms: number): string {", ui: { ok: true, ms: 4 } },
  {
    role: "assistant",
    content: "The loop divides once too often when the value is exactly 1024. I'll rewrite that part.",
    reasoning_content: "The do/while compares after dividing, so values just under the next unit are reported one unit too low. Start from the first unit and compare before dividing.",
    tool_calls: [{ id: "t2", type: "function", function: { name: "edit_file", arguments: JSON.stringify({ path: "src/utils/format.ts", old_string: "  let i = -1;", new_string: "  let i = 0;" }) } }],
    ui: { tok_s: 36.9, tokens: 212, prompt_tokens: 3410, cache_n: 3120, prompt_ms: 96 },
  },
  {
    role: "tool", tool_call_id: "t2", name: "edit_file",
    content: "Edited src/utils/format.ts (+4 -3, now 49 lines) · version 9b1e04d2",
    ui: { ok: true, ms: 7, change: { path: "src/utils/format.ts", kind: "edit", added: 4, removed: 3, diff } },
  },
  {
    role: "assistant",
    content: "",
    tool_calls: [{ id: "t3", type: "function", function: { name: "run_shell", arguments: JSON.stringify({ command: "npm test -- format" }) } }],
    ui: { tok_s: 37.2, tokens: 24, prompt_tokens: 3560, cache_n: 3410, prompt_ms: 61 },
  },
  { role: "tool", tool_call_id: "t3", name: "run_shell", content: " PASS  src/utils/format.test.ts\n  ✓ formats bytes (3 ms)\n  ✓ formats durations (1 ms)\n\nTests: 2 passed, 2 total\n[exit code 0]", ui: { ok: true, ms: 2140 } },
  {
    role: "assistant",
    content: "Fixed. `formatBytes` now divides before comparing, caps at TB and drops the decimal for values ≥ 10:\n\n```ts\nformatBytes(1048576) // \"1.0 MB\"\nformatBytes(52428800) // \"50 MB\"\n```\n\nBoth tests pass.",
    ui: { tok_s: 37.8, tokens: 96, prompt_tokens: 3770, cache_n: 3560, prompt_ms: 74 },
  },
];

const chat: Chat = { id: "c1", title: "Fix formatBytes rounding", updated: now, messages };

/** a planning chat: many look-only steps (folded into "Explored"), a plan document, its approval, then work */
function planChat(): Chat {
  let n = 0;
  const call = (name: string, args: object) => ({ id: `p${++n}`, type: "function" as const, function: { name, arguments: JSON.stringify(args) } });
  const msgs: Msg[] = [{ role: "user", content: "how can we improve the application? create a plan" }];
  const step = (content: string, ...calls: ReturnType<typeof call>[]) => {
    msgs.push({ role: "assistant", content, tool_calls: calls, ui: { tok_s: 38.4, tokens: 41 } });
    for (const c of calls) msgs.push({ role: "tool", tool_call_id: c.id, content: "(file text)", ui: { ok: true, ms: 4 } });
  };
  step("", call("list_dir", { path: "." }), call("read_file", { path: "src/main.tsx" }));
  step("", call("read_file", { path: "README.md" }), call("list_dir", { path: "src/utils" }));
  step("", call("read_file", { path: "src/utils/format.ts" }));
  step("", call("grep", { pattern: "formatBytes" }), call("read_file", { path: "src/utils/format.test.ts" }));
  const pc = call("submit_plan", { title: "Fix formatBytes rounding", plan: "## Goal" });
  msgs.push({ role: "assistant", content: "I've read the helper and its tests. Here is the plan.", tool_calls: [pc] });
  msgs.push({ role: "tool", tool_call_id: pc.id, content: "saved", ui: { ok: true, ms: 17, plan_doc: { title: "Fix formatBytes rounding", path: `${WS}\\.harness\\plans\\01-fix-formatbytes.md`, rel: ".harness/plans/01-fix-formatbytes.md", state: "auto" } } });
  msgs.push({ role: "user", content: "The plan is approved: .harness/plans/01-fix-formatbytes.md. Read the plan file first (I may have edited it), then carry it out.", ui: { checkpoint_id: "k1", approval: { mode: "auto", title: "Fix formatBytes rounding", path: `${WS}\\.harness\\plans\\01-fix-formatbytes.md`, rel: ".harness/plans/01-fix-formatbytes.md" } } });
  step("", call("read_file", { path: ".harness/plans/01-fix-formatbytes.md" }), call("read_file", { path: "src/utils/format.ts" }));
  step("", call("update_plan", { steps: [] }));
  step("", call("edit_file", { path: "src/utils/format.ts" }));
  step("", call("run_shell", { command: "npm test -- format" }));
  step("", call("edit_file", { path: "src/utils/format.test.ts" }), call("run_shell", { command: "npm test" }));
  // what those edits changed, for the "files changed" list
  const diffs: Record<string, [number, number]> = { "src/utils/format.ts": [4, 3], "src/utils/format.test.ts": [12, 0] };
  for (const m of msgs) {
    const c = m.role === "assistant" ? m.tool_calls?.find((t) => t.function.name === "edit_file") : undefined;
    if (!c) continue;
    const path = JSON.parse(c.function.arguments).path as string;
    const r = msgs.find((x) => x.role === "tool" && x.tool_call_id === c.id);
    if (r && diffs[path]) r.ui = { ...r.ui, change: { path, kind: "edit", added: diffs[path][0], removed: diffs[path][1], diff: "" } };
  }
  msgs.push({ role: "assistant", content: "Step 2: rewriting the loop.", ui: { tok_s: 37.1, tokens: 12 } });
  return { id: "c4", title: "Improve the app (plan)", updated: now - 60000, messages: msgs };
}

const logs: LogEntry[] = [
  { seq: 1, ts: now - 90_000, level: "info", source: "app", msg: "Harness 0.1.0 started" },
  { seq: 2, ts: now - 89_000, level: "info", source: "engine", msg: "loading model…" },
  { seq: 3, ts: now - 88_500, level: "info", source: "engine", msg: "llama_model_loader: loaded meta data with 36 key-value pairs from qwen2.5-coder-7b-instruct-q4_k_m.gguf" },
  { seq: 4, ts: now - 80_000, level: "info", source: "engine", msg: "srv  load_model: context size 16384, n_slots 1" },
  { seq: 5, ts: now - 79_800, level: "info", source: "engine", msg: "engine ready" },
  { seq: 6, ts: now - 79_000, level: "warn", source: "mcp:github", msg: "GITHUB_TOKEN not set; only public repositories are available" },
  { seq: 7, ts: now - 78_500, level: "info", source: "mcp:github", msg: "connected, 26 tools" },
  { seq: 8, ts: now - 60_000, level: "info", source: "agent", msg: "run started", run_id: "r1" },
  { seq: 9, ts: now - 52_000, level: "warn", source: "agent", msg: "edit_file failed: old_string not found exactly. Closest text is at lines 14-16 (2 of 3 lines match).", run_id: "r1" },
  { seq: 10, ts: now - 40_000, level: "info", source: "agent", msg: "run finished: done", run_id: "r1" },
  { seq: 11, ts: now - 20_000, level: "error", source: "mcp:sqlite", msg: "failed to connect: could not start uvx: program not found" },
];

const run = {
  summary: {
    run_id: "r1", chat_id: "c1", started: now - 60_000, ms: 19_850, reason: "done", error: null,
    model: "qwen2.5-coder-7b-instruct-q4_k_m", engine: "llama", ctx: 16384, tier: "small",
    turns: 4, tool_calls: 3, tool_errors: 0, prompt_tokens: 13_860, cached_tokens: 10_090, completion_tokens: 373, prompt_ms: 1711,
  },
  events: [
    { kind: "turn", t: 2600, secs: 2.6, ttft_ms: 1490, prompt_tokens: 3120, cache_n: 0, prompt_ms: 1480, tokens: 41, tok_s: 38.4 },
    { kind: "tool", t: 2610, name: "read_file", ok: true, ms: 4 },
    { kind: "turn", t: 8400, secs: 5.8, ttft_ms: 110, prompt_tokens: 3410, cache_n: 3120, prompt_ms: 96, tokens: 212, tok_s: 36.9 },
    { kind: "tool", t: 8410, name: "edit_file", ok: true, ms: 7, change: { path: "src/utils/format.ts", added: 4, removed: 3 } },
    { kind: "turn", t: 9200, secs: 0.8, ttft_ms: 70, prompt_tokens: 3560, cache_n: 3410, prompt_ms: 61, tokens: 24, tok_s: 37.2 },
    { kind: "tool", t: 11_350, name: "run_shell", ok: true, ms: 2140 },
    { kind: "turn", t: 14_000, secs: 2.6, ttft_ms: 85, prompt_tokens: 3770, cache_n: 3560, prompt_ms: 74, tokens: 96, tok_s: 37.8 },
  ],
};

/** Test hook: a page script can set `window.__mockData = { models, settings }` (e.g. a real library) before load. */
const injected = (globalThis as { __mockData?: { models?: unknown[]; settings?: Partial<Settings> } }).__mockData;
if (injected?.settings) Object.assign(settings, injected.settings);

// (typed as the sample list: injected data has the same shape)
const models = injected?.models ? (injected.models as never) : [
  { id: "m1", name: "qwen2.5-coder-7b-instruct", arch: "qwen2", quant: "Q4_K_M", size_bytes: 4.68e9, ctx_train: 32768, moe: false, parts: [], mmproj: null, engine: "llama", auto_engine: "llama", profile: null, kv: { layers: 28, heads: 28, kv_heads: 4, embd: 3584, key_len: 0, value_len: 0, full_attn_every: 0 } },
  { id: "m2", name: "Qwen3-30B-A3B-Instruct", arch: "qwen3moe", quant: "Q4_K_XL", size_bytes: 17.7e9, ctx_train: 262144, moe: true, parts: [], mmproj: null, engine: "llama", auto_engine: "llama", profile: null, kv: { layers: 48, heads: 32, kv_heads: 4, embd: 2048, key_len: 128, value_len: 128, full_attn_every: 0 }, experts: 128, experts_used: 8 },
  { id: "m4", name: "strata-example-moe", arch: "qwen35moe", quant: "UD-Q4_K_XL", size_bytes: 22.1e9, ctx_train: 262144, moe: true, parts: [], mmproj: null, engine: "polystrata", auto_engine: "polystrata", profile: "C:\\Tools\\PolyStrata\\terminal\\strata-example.json", poly_vision: "can", kv: { layers: 40, heads: 16, kv_heads: 2, embd: 2048, key_len: 256, value_len: 256, full_attn_every: 4 }, experts: 256, experts_used: 8 },
  // sliding-window and looped layers (the shape read from an Inkling 2 Mini GGUF), and a 1M training context
  { id: "m5", name: "example-looped-moe", arch: "inkling2_loop", quant: "UD-Q2_K_XL", size_bytes: 9.1e9, ctx_train: 1048576, moe: true, parts: [], mmproj: null, engine: "llama", auto_engine: "llama", profile: null, kv: { layers: 24, heads: 24, kv_heads: 8, embd: 2304, key_len: 128, value_len: 128, full_attn_every: 0, full_apps: 8, swa_apps: 40, swa_window: 1024, swa_key_len: 128, swa_value_len: 128 }, experts: 128, experts_used: 8 },
  { id: "m3", name: "gemma-3-12b-it", arch: "gemma3", quant: "Q5_K_M", size_bytes: 8.4e9, ctx_train: 131072, moe: false, parts: [], mmproj: "x", engine: "llama", auto_engine: "llama", profile: null },
];

const evalScenarios = [
  { id: "fix_bug", name: "Fix a one-line bug", prompt: "" },
  { id: "rename", name: "Rename across two files", prompt: "" },
  { id: "insert_large", name: "Add a function to a 300-line file", prompt: "" },
  { id: "json_multi", name: "Change two settings in JSON", prompt: "" },
  { id: "find_value", name: "Find a value in a large file", prompt: "" },
  { id: "create_file", name: "Create a new file", prompt: "" },
];

function evalBatch(model: string, started: number, pass: boolean[]) {
  const results = evalScenarios.map((s, i) => ({
    scenario: s.id, name: s.name, passed: pass[i], detail: pass[i] ? "" : "original line changed or lost", ms: 6000 + i * 2100, end: "done",
    turns: 3 + (i % 3), tool_calls: 3 + i, tool_errors: pass[i] ? 0 : 2, edit_failures: pass[i] ? 0 : 2, rewrites: pass[i] ? 0 : 1, recovered: i === 1 ? 1 : 0, completion_tokens: 300,
  }));
  return { id: `b${started}`, started, ms: 60000, model, engine: "llama", ctx: 16384, passed: pass.filter(Boolean).length, total: pass.length, cancelled: false, results };
}

const FORMAT_BEFORE = [
  "export function formatBytes(n: number): string {",
  "  if (n < 1024) return `${n} B`;",
  '  const units = ["KB", "MB", "GB", "TB"];',
  "  let i = -1;",
  "  do { n /= 1024; i++; } while (n >= 1024);",
  '  return n.toFixed(1) + " " + units[i];',
  "}",
  "",
  "export function formatDuration(ms: number): string {",
  "  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;",
  "}",
  "",
].join("\n");

const FORMAT_AFTER = FORMAT_BEFORE.replace(
  ["  let i = -1;", "  do { n /= 1024; i++; } while (n >= 1024);", '  return n.toFixed(1) + " " + units[i];'].join("\n"),
  ["  let i = 0;", "  let v = n / 1024;", "  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }", "  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;"].join("\n"),
);

/** a small fake workspace: relative path -> content */
const TREE: Record<string, string> = {
  ".harness\\plans\\01-fix-formatbytes.md": "# Fix formatBytes rounding\n\n## Goal\nShow 1 MiB as 1.0 MB instead of 1024.0 KB.\n\n## Changes\n- `src/utils/format.ts`: divide before comparing, cap at TB.\n- `src/utils/format.test.ts`: add the 1 MiB and 50 MB cases.\n\n## Steps\n1. Read `format.ts` and its tests.\n2. Rewrite the loop in `formatBytes`. Check: the new tests pass.\n3. Run the whole test suite. Check: nothing else broke.\n\n## Risks and questions\n- [ ] Should 1000 bytes show as `1000 B` or `1.0 KB`?\n- [ ] Is anything else calling `formatBytes` with negative numbers?\n",
  "src\\utils\\format.ts": FORMAT_AFTER,
  "src\\utils\\format.test.ts": 'import { formatBytes } from "./format";\n\ntest("formats bytes", () => {\n  expect(formatBytes(1048576)).toBe("1.0 MB");\n});\n',
  "src\\main.tsx": 'import { render } from "preact";\nimport { App } from "./App";\n\nrender(<App />, document.getElementById("app")!);\n',
  "src\\App.tsx": "export function App() {\n  return <h1>demo</h1>;\n}\n",
  "src\\styles.css": "body {\n  margin: 0;\n  font: 14px system-ui;\n}\n",
  "Cargo.toml": '[package]\nname = "demo"\nversion = "0.1.0"\n',
  "package.json": '{\n  "name": "demo-app",\n  "version": "1.0.0",\n  "scripts": { "test": "vitest" }\n}\n',
  "README.md": "# demo-app\n\nA small demo.\n",
  ".gitignore": "dist\nnode_modules\n",
  "dist\\index.js": "console.log(1);\n",
};
const FILES: Record<string, string> = Object.fromEntries(Object.entries(TREE).map(([r, t]) => [`${WS}\\${r}`.toLowerCase(), t]));

const SKILLS: { name: string; description: string; dir: string; source: "built-in" | "installed" | "personal" | "project" }[] = [
  { name: "icm-architect", description: "Design a process, idea or body of knowledge into an ICM (Interpretable Context Methodology) workspace, where folder structure is the agent architecture, or restructure an existing folder, repo or vault into one.", dir: "C:\\Users\\demo\\AppData\\Roaming\\harness\\skills\\built-in\\icm-architect", source: "built-in" },
  { name: "release-notes", description: "Write release notes from the commits since the last tag.", dir: "D:\\demo-app\\.agents\\skills\\release-notes", source: "project" },
];

// Theme catalog: made-up packages, each with a dark and sometimes a light variant
const CATALOG = [
  ["Ember Night", "A warm dark theme with amber accents", 2_400_000, ["#17120f", "#f2a65a", "#e8d9c9"], ["#fbf6f0", "#c2622d", "#3a2c22"]],
  ["Harbor", "Calm blues for long sessions", 860_000, ["#0f1720", "#5fb3d9", "#d4e2ec"], null],
  ["Moss", "Muted greens, easy on the eyes", 310_000, ["#121712", "#8fbf6a", "#dbe5d3"], ["#f4f7f0", "#4f8a2b", "#25301f"]],
  ["Neon Grid", "High contrast with bright accents", 95_000, ["#0b0b12", "#ff4fd8", "#e9e6ff"], null],
  ["Paperback", "A soft light theme", 54_000, null, ["#f7f3ea", "#7a5cc2", "#2d2a26"]],
].map(([name, description, downloads, dark, light]) => {
  const slug = String(name).toLowerCase().replace(/\s+/g, "-");
  return {
    id: `demo.${slug}`, name: String(name), publisher: "demo", description: String(description), downloads: Number(downloads), version: "1.0.0",
    download: `https://open-vsx.org/api/demo/${slug}/1.0.0/file/demo.${slug}-1.0.0.vsix`, icon: "",
    variants: [dark && [`${name}`, "vs-dark", dark], light && [`${name} Light`, "vs", light]].filter(Boolean) as [string, string, string[]][],
  };
});

/** A .vsix (a zip, files stored as they are) holding the package's colour themes. */
function mockVsix(e: (typeof CATALOG)[number]): ArrayBuffer {
  const files: Record<string, string> = {
    "extension/package.json": JSON.stringify({ contributes: { themes: e.variants.map(([label, ui], i) => ({ label, uiTheme: ui, path: `./themes/${i}.json` })) } }),
  };
  e.variants.forEach(([label, ui, [bg, accent, fg]], i) => {
    files[`extension/themes/${i}.json`] = JSON.stringify({
      name: label, type: ui === "vs" ? "light" : "dark",
      colors: { "editor.background": bg, "editor.foreground": fg, "button.background": accent, "focusBorder": accent },
      tokenColors: [{ scope: "keyword", settings: { foreground: accent } }],
    });
  });
  const enc = new TextEncoder();
  const parts: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = enc.encode(text);
    const n = enc.encode(name);
    const lh = new DataView(new ArrayBuffer(30));
    lh.setUint32(0, 0x04034b50, true); lh.setUint32(18, data.length, true); lh.setUint32(22, data.length, true); lh.setUint16(26, n.length, true);
    parts.push(new Uint8Array(lh.buffer), n, data);
    const ch = new DataView(new ArrayBuffer(46));
    ch.setUint32(0, 0x02014b50, true); ch.setUint32(20, data.length, true); ch.setUint32(24, data.length, true); ch.setUint16(28, n.length, true); ch.setUint32(42, offset, true);
    central.push(new Uint8Array(ch.buffer), n);
    offset += 30 + n.length + data.length;
  }
  const size = central.reduce((s, x) => s + x.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  const count = Object.keys(files).length;
  end.setUint32(0, 0x06054b50, true); end.setUint16(8, count, true); end.setUint16(10, count, true); end.setUint32(12, size, true); end.setUint32(16, offset, true);
  const all = [...parts, ...central, new Uint8Array(end.buffer)];
  const out = new Uint8Array(all.reduce((s, x) => s + x.length, 0));
  let p = 0;
  for (const x of all) { out.set(x, p); p += x.length; }
  return out.buffer;
}

function listDir(dir: string) {
  const rel = dir.length > WS.length ? dir.slice(WS.length + 1) : "";
  const prefix = rel ? `${rel}\\` : "";
  const seen = new Map<string, boolean>();
  for (const r of Object.keys(TREE)) {
    if (!r.startsWith(prefix)) continue;
    const rest = r.slice(prefix.length).split("\\");
    seen.set(rest[0], rest.length > 1 || seen.get(rest[0]) === true);
  }
  return [...seen.entries()]
    .map(([name, isDir]) => ({ name, path: `${dir}\\${name}`, is_dir: isDir, size: isDir ? 0 : (TREE[prefix + name]?.length ?? 0), ignored: name === "dist" }))
    .sort((x, y) => Number(y.is_dir) - Number(x.is_dir) || x.name.localeCompare(y.name));
}

export function installMock() {
  mockWindows("main");
  mockIPC(
    (cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      switch (cmd) {
        case "settings_get": return { ...settings };
        case "settings_patch": Object.assign(settings, a.patch); return { ...settings };
        case "chat_list": return [{ id: "c1", title: chat.title, updated: now }, { id: "c2", title: "Add dark mode to settings page", updated: now - 3.6e6 }, { id: "c3", title: "Explain the build pipeline", updated: now - 8.64e7 }, { id: "c4", title: "Improve the app (plan)", updated: now - 60000 }];
        case "chat_load": return (args as { id?: string } | undefined)?.id === "c4" ? planChat() : chat;
        case "chat_save": case "chat_delete": return null;
        case "bg_list": return [{ id: "bg-1", command: "npm run build", running: true, exit_code: null, stopped: false, started_ms: now - 74000, secs: 74, delivered: false }];
        case "bg_take": return [];
        case "bg_stop": return "Stopping bg-1";
        case "models_scan": return models;
        case "llama_latest": return { tag: "b13002", published: new Date().toISOString(), recommended: "vulkan", assets: [
          { variant: "vulkan", name: "llama-b13002-bin-win-vulkan-x64.zip", size: 38.6e6, url: "", digest: "x" },
          { variant: "cuda-13.5", name: "llama-b13002-bin-win-cuda-13.5-x64.zip", size: 234e6, url: "", digest: "x", extra: { variant: "cuda-13.5", name: "cudart", size: 426e6, url: "", digest: "x" } },
          { variant: "rocm-10.0", name: "llama-b13002-bin-win-rocm-10.0-x64.zip", size: 315e6, url: "", digest: "x" },
          { variant: "cpu", name: "llama-b13002-bin-win-cpu-x64.zip", size: 25e6, url: "", digest: "x" }] };
        case "llama_builds": return [{ tag: "b11370", variant: "your own", dir: "C:\\llama.cpp", server: "C:\\llama.cpp\\llama-server.exe", managed: false, active: true }];
        case "llama_version": return "version: 0.5.0-dev (build 11370, commit bed0a8566)";
        case "polystrata_latest": return { tag: "v0.2.20-poly.10", published: "", url: "https://github.com/simplexai-labs/PolyStrata/releases" };
        case "poly_inspect": return { supported: true, verdict: "Strata: Qwen4-35B-A3B (architecture 'qwen4exp'): PolyStrata runs it on the strata-poly engine; install it with --family qwen4 or --custom-gguf <file>", details: "routed experts 33.02B 5.17 bits/w", target: "E:\\Models\\x.gguf" };
        case "poly_custom_setup": return null;
        case "poly_vision_plan": return { can_add: true, has_vision: false, arch: "qwen4exp", reason: "This downloads mmproj-BF16.gguf (0.9 GB), builds the picture reader from PolyStrata's source with your Visual Studio C++ tools (a minute or less), adds the picture reader to this model's profile: the CPU reads the pictures, so no VRAM is used.", mmproj_gb: 0.9, mmproj_present: false, reader_present: false, can_build: true };
        case "poly_add_vision": return null;
        case "poly_vision_support": return { available: false, backend: "hip", reason: "The AMD engine of this PolyStrata has no image reader (its build file says so), so a model set up here answers in text only. Use the Add image input link on the model in the Models list: it builds a CPU reader from PolyStrata's source." };
        case "term_open": return { id: "t1", shell: "PowerShell", cwd: "C:\\Users\\you\\project" };
        case "term_write": case "term_kill": return null;
        case "kv_disk_info": return { mode: "auto", dir: "C:\\Users\\you\\AppData\\Roaming\\harness\\kvcache\\slots", drive: "ssd", drive_name: "Samsung SSD 870 EVO 500GB", decision: { on: false, reason: "Off by default: the folder is on an SSD, and saving the cache there spends its write endurance. Not recommended, but you can turn it on." }, used_bytes: 0, written_bytes: 0, max_gb: 20, prefill_tok_s: 512, disk_tok_s: null };
        case "kv_disk_clear": return 0;
        case "code_defs": return a.name === "formatBytes" ? [{ path: `${WS}\\src\\utils\\format.ts`, rel: "src/utils/format.ts", line: 1, kind: "function", name: "formatBytes", text: "export function formatBytes(n: number): string", parent: null }] : [];
        case "code_refs": return a.name === "formatBytes" ? [{ path: `${WS}\\src\\utils\\format.test.ts`, rel: "src/utils/format.test.ts", line: 4, kind: "reference", name: "formatBytes", text: 'expect(formatBytes(1048576)).toBe("1.0 MB");', parent: null }] : [];
        case "agent_runs": return [
          { id: "fg-1", chat_id: "c1", command: "npm test", kind: "foreground", running: true, exit_code: null, stopped: false, started_ms: Date.now() - 42000, secs: 42 },
          { id: "bg-1", chat_id: "c1", command: "npm run dev", kind: "background", running: true, exit_code: null, stopped: false, started_ms: Date.now() - 300000, secs: 300 },
          { id: "fg-0", chat_id: "c1", command: "git status", kind: "foreground", running: false, exit_code: 0, stopped: false, started_ms: Date.now() - 900000, secs: 1 },
        ];
        case "agent_run_output": return "> vite\n  ready in 312 ms\n  Local: http://localhost:1420/\n";
        case "agent_run_stop": return null;
        case "poly_engine_repair": return false;
        case "polystrata_installs": return [{ dir: "C:\\Tools\\PolyStrata", version: null, git: false, profiles: 3 }, { dir: "C:\\Tools\\PolyStrata-new", version: "v0.2.20-poly.9", git: true, profiles: 1 }];
        case "poly_catalog": return { summary: "", contexts: [8192, 32768, 65536, 131072, 262144], context_note: "longer contexts need more VRAM (fewer experts fit on the GPU)",
          this_pc: { ram_gb: 31.9, gpus: [{ name: "Example GPU", vram_gb: 15.9, vendor: "amd" }] },
          recommendation: { family: "qwen36", model: "UD-Q4_K_M", title: "Qwen3.6-35B-A3B UD-Q4_K_M", context: 65536, why: "32 GB of RAM + 16 GB of VRAM: the 40 GB tier" },
          families: [
            { family: "qwen36", title: "Qwen3.6-35B-A3B", about: "general chat and code", experimental: false, images: true, sizes: [
              { model: "UD-Q4_K_M", about: "4-bit, good quality", download_gb: 22.7, ram_needed_gb: 27, experimental: false, images: true, on_this_pc: "fits", installed: false, id: "q4", engine_min: null },
              { model: "UD-Q6_K_XL", about: "6-bit, near lossless", download_gb: 32.6, ram_needed_gb: 44, experimental: false, images: true, on_this_pc: "may run slower", installed: false, id: "q6", engine_min: null }] },
            { family: "gemma4", title: "Gemma 4 26B-A4B", about: "Google's MoE", experimental: true, images: true, sizes: [
              { model: "UD-Q3_K_M", about: "3-bit", download_gb: 13.2, ram_needed_gb: 18, experimental: true, images: true, on_this_pc: "fits", installed: true, id: "g3", engine_min: null }] }] };
        case "poly_install_plan": {
          const a = (args as { args: { family: string; model: string; context?: number; gguf_dir?: string } }).args;
          return { summary: "", plan: { title: `${a.family} ${a.model}`, family: a.family, model: a.model, context: a.context ?? 65536, images: "yes", download_gb: 22.7,
            download_left_gb: a.gguf_dir ? 0 : 22.7, files_complete: false, partly_downloaded: false, ram: "fits", data_folder: "C:\\Tools\\PolyStrata-data",
            model_folder: `C:\\Tools\\PolyStrata-data\\models\\${a.family}-${a.model}`, disk_free_gb: 412, disk_needed_gb: 30, disk_short: null,
            already_installed: false, takes: "about 20-90 minutes, mostly the download" } };
        }
        case "poly_install_start":
          polyJob = { running: true, result: "running", family: "qwen36", model: "UD-Q4_K_M", started: new Date().toISOString(), label: "Downloading the model",
            parts: [{ kind: "model", name: "Model files", done_gb: 0, total_gb: 22.7, state: "downloading" }] };
          return { summary: "started" };
        case "poly_install_status":
          if (polyJob?.running && polyJob.parts) {
            const p = polyJob.parts[0];
            p.done_gb = Math.min(p.total_gb, p.done_gb + 4);
            if (p.done_gb >= p.total_gb) polyJob = { ...polyJob, running: false, result: "installed" };
          }
          return { install: polyJob, summary: "" };
        case "poly_install_cancel":
          if (polyJob) polyJob = { ...polyJob, running: false, result: "ended unexpectedly (no exit code recorded)", error: "stopped" };
          return { summary: "stopped" };
        case "window_glass": return "none";
        case "web_test": return (a.key as string)?.length ? "Brave works: 3 results, the first is “Rust Programming Language”." : "DuckDuckGo works: 3 results, the first is “Rust Programming Language”.";
        case "sandbox_capabilities": return { process_limit: true, memory_limit: true, confines_writes: false };
        case "mem_info": return { gpu: "Example GPU", vram_total: 16 * 2 ** 30, vram_free: 15.1 * 2 ** 30, ram_total: 32 * 2 ** 30, ram_free: 14.2 * 2 ** 30, cpu_cores: 8, cpu_threads: 16 };
        case "engine_status": return { state: "ready", engine: "llama", model_id: "m1", model_name: "qwen2.5-coder-7b-instruct", port: 8081, base_url: "http://127.0.0.1:8081", error: "", uptime_secs: 420, vision: true };
        case "engine_log": return logs.filter((l) => l.source === "engine").map((l) => l.msg);
        case "mcp_status": return [
          { name: "github", transport: "stdio", state: "ready", error: "", tools: [{ name: "search_repositories", description: "Search for GitHub repositories" }], lazy: false, summary: "", pid: 0, idle_minutes: 0 },
          { name: "sqlite", transport: "stdio", state: "error", error: "could not start uvx: program not found", tools: [], lazy: false, summary: "", pid: 0, idle_minutes: 0 },
        ];
        case "playwright_preset": return { command: "npx", args: ["-y", "@playwright/mcp@latest", ...(a?.headless ? ["--headless"] : []), ...(a?.isolated ? ["--isolated"] : []), "--browser", "msedge"], cwd: "C:/data/browser", lazy: true, idleMinutes: 10, summary: "Headless browser inspection", detected: "msedge" };
        case "mcp_stop": return null;
        case "mcp_get_config": return '{\n  "mcpServers": {}\n}';
        case "checkpoint_touched": return { cp1: 1 };
        case "checkpoint_plan": return [{ path: `${WS}\\src\\utils\\format.ts`, action: "restore", conflict: false, added: 3, removed: 4 }];
        case "checkpoint_restore": return { undo_id: "undo_1", restored: [] };
        case "logs_tail": return logs;
        case "trace_list": return [run.summary, { ...run.summary, run_id: "r0", started: now - 7.2e6, ms: 4200, turns: 1, tool_calls: 0, reason: "error", error: "context_overflow: the conversation no longer fits", prompt_tokens: 0, cached_tokens: 0 }];
        case "trace_get": return run;
        case "eval_list": return evalScenarios;
        case "provider_models": return ["deepseek-r1-distill-llama-70b", "gemma2-9b-it", "llama-3.1-8b-instant", "moonshotai/kimi-k2-instruct", "openai/gpt-oss-120b", "qwen/qwen3-32b"];
        case "hf_browse": return [
          { id: "unsloth/Qwen3.6-35B-A3B-GGUF", downloads: 2_480_000, likes: 1450, pipeline: "image-text-to-text", updated: new Date(now - 3 * 8.64e7).toISOString() },
          { id: "bartowski/gemma-4-26B-A4B-it-GGUF", downloads: 912_000, likes: 610, pipeline: "image-text-to-text", updated: new Date(now - 9 * 8.64e7).toISOString() },
          { id: "unsloth/Qwen3.8-27B-GGUF", downloads: 8_180_000, likes: 7128, updated: new Date(now - 20 * 8.64e7).toISOString() },
          { id: "ggml-org/gpt-oss-20b-GGUF", downloads: 640_000, likes: 402, pipeline: "text-generation", updated: new Date(now - 70 * 8.64e7).toISOString() },
          { id: "lmstudio-community/Mistral-Small-4-24B-Instruct-GGUF", downloads: 210_000, likes: 188, pipeline: "text-generation", updated: new Date(now - 40 * 8.64e7).toISOString() },
        ];
        case "eval_results": return [evalBatch("qwen2.5-coder-7b-instruct-q4_k_m", now - 3.6e6, [true, true, false, true, true, true]), evalBatch("gemma-3-12b-it-Q5_K_M", now - 8.64e7, [true, false, false, true, true, true])];
        case "fs_list": return listDir(String(a.path));
        case "fs_find": {
          const q = String(a.query ?? "").toLowerCase();
          const fits = (r: string) => { let i = 0; for (const ch of r.toLowerCase()) if (ch === q[i]) i++; return i === q.length; };
          return Object.keys(TREE).filter(fits).slice(0, Number(a.limit ?? 8)).map((r) => ({ path: `${WS}\\${r}`, rel: r.replace(/\\/g, "/") }));
        }
        case "chat_search": {
          const q = String(a.query ?? "").toLowerCase();
          return q.includes("round") ? [{ id: "c4", title: "Improve the app (plan)", updated: now - 60000, snippet: "…the helper and its tests. Fix formatBytes rounding so 1536 shows as 1.5 KB…" }] : [];
        }
        case "agent_nudge": return null;
        case "skills_list": {
          const off = new Set(settings.skills_off ?? []);
          return SKILLS.map((s) => ({ ...s, enabled: !off.has(s.name) }));
        }
        case "skill_install": {
          if (!/github\.com\/[\w.-]+\/[\w.-]+/.test(String(a.url))) throw "Give a GitHub link, like https://github.com/owner/repo";
          const name = String(a.url).replace(/\/+$/, "").split("/").pop()!;
          SKILLS.splice(1, 0, { name, description: "A skill installed in the demo.", dir: `C:\\Users\\demo\\AppData\\Roaming\\harness\\skills\\installed\\${name}`, source: "installed" });
          return [name];
        }
        case "skill_remove": { const i = SKILLS.findIndex((s) => s.dir === a.dir); if (i >= 0) SKILLS.splice(i, 1); return null; }
        case "skill_reveal": return null;
        case "theme_catalog": {
          const q = String(a.query ?? "").toLowerCase();
          const list = CATALOG.filter((e) => !q || `${e.name} ${e.description}`.toLowerCase().includes(q));
          const from = Number(a.offset ?? 0);
          return { total: list.length, entries: list.slice(from, from + 24) };
        }
        case "theme_download": {
          const e = CATALOG.find((x) => x.download === a.url);
          if (!e) throw "Download failed: 404";
          return mockVsix(e);
        }
        case "fs_open": {
          const p = String(a.path);
          const t = FILES[p.toLowerCase()];
          if (t === undefined) throw "file not found";
          return { path: p, text: t, version: `v${t.length}`, size: t.length, crlf: false, bom: false, encoding: "utf8", readonly: false };
        }
        case "fs_save": FILES[String(a.path).toLowerCase()] = String(a.text); return { version: `v${String(a.text).length}` };
        case "fs_watch": case "fs_create": case "fs_rename": case "fs_delete": case "fs_reveal": return null;
        case "checkpoint_file_base": return FORMAT_BEFORE;
        case "fs_read": return { text: "# demo-app\n\nA small demo.", truncated: false, binary: false, size: 30 };
        default: return null;
      }
    },
    { shouldMockEvents: true },
  );
  // open the sample chat once the app has loaded
  setTimeout(() => {
    void import("../state").then((s) => {
      // the app's own module instance, for scripted UI checks
      (window as unknown as { __state: typeof s }).__state = s;
      void s.openChat("c1");
    });
  }, 50);
  (window as unknown as { __mockEmit: typeof emit }).__mockEmit = emit;
}
