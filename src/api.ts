import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Settings {
  model_dirs: string[];
  polystrata_dir: string;
  polystrata_data_dir: string;
  /** keep the engine's prompt cache on disk: auto (off on an SSD, on for a hard disk when faster), on, off */
  kv_disk: "auto" | "on" | "off" | string;
  /** its folder for llama.cpp (empty: the app's data folder) */
  kv_disk_dir: string;
  kv_disk_max_gb: number;
  llama_server: string;
  workspace: string;
  ctx: number;
  max_turns: number;
  auto_approve: boolean;
  temperature: number;
  system_prompt: string;
  /** index the workspace's definitions: overview in the prompt plus the code_map tool */
  code_map: boolean;
  /** before finishing after changing files, run the project's own check and give the model the result */
  verify_work: boolean;
  engine_overrides: Record<string, string>;
  serve_on_network: boolean;
  api_key: string;
  poly_port: number;
  llama_port: number;
  gpu_layers: number;
  flash_attn: "auto" | "on" | "off";
  cache_type_k: string;
  cache_type_v: string;
  parallel: number;
  llama_extra_args: string;
  providers: Provider[];
  hf_token: string;
  /** web_search and web_fetch for the model */
  web_tools?: boolean;
  /** start a turn when a background command ends while the chat is idle */
  bg_autorun?: boolean;
  ask_file_edits?: boolean;
  /** commands in Agent mode; "" follows auto_approve */
  run_mode?: RunMode | "";
  protect_external?: boolean;
  protect_delete?: boolean;
  protect_dotfiles?: boolean;
  protect_mcp?: boolean;
  /** Brave Search API key; without one web_search uses DuckDuckGo */
  brave_key?: string;
  /** keys are stored in Windows Credential Manager (read-only for the UI) */
  secrets_in_keyring?: boolean;
  shell_allow: string[];
  shell_deny: string[];
  /** the first-run setup guide was finished or dismissed */
  onboarding_done?: boolean;
  /** most processes a shell command may have alive at once; 0 = no limit */
  shell_max_processes: number;
  /** most memory (MiB) the processes of a shell command may commit together; 0 = no limit */
  shell_max_memory_mib: number;
  trusted: string[];
  theme: Theme;
  /** Frosted glass: darkness of the neutral tint over the blurred desktop, 0-90 */
  glass_tint: number;
  /** Frosted glass: tint colour "#rrggbb" */
  glass_color: string;
  /** Frosted glass: the app's own tint (true) or Windows' backdrop and tint (false) */
  glass_own_tint: boolean;
  /** Liquid glass: bend what is under floating pieces near their edges (default on) */
  glass_refract?: boolean;
  /** Liquid glass: 0 (clear) to 90 (tinted) percent, default 30 */
  liquid_tint?: number;
  /** Windows notification when a run finishes or needs approval while the app is in the background */
  notify?: boolean;
  /** your changes to each theme: theme name → token ("bg", "accent", "radius", "font-scale"…) → value */
  theme_custom?: Record<string, Record<string, string>>;
  /** names of agent skills turned off */
  skills_off?: string[];
  /** most recent first, at most 8 */
  recent_workspaces: string[];
  /** per-model load options; unset fields use the global settings above */
  model_configs: Record<string, LoadConfig>;
}

export type Theme = "glass" | "liquid" | "graphite" | "classic" | "light" | "dusk" | "mist" | "hearth" | "paper" | "system" | "system-soft-cool" | "system-soft-warm";

/** A chat's saved prompt cache: what made it, and whether the loaded model can use it (slotcache.rs). */
export interface SavedCache {
  model_id: string;
  model_name: string;
  engine: string;
  ctx: number;
  config: LoadConfig;
  tokens: number;
  reusable: boolean;
}

/** Load options for one model (LM Studio style). Unset = use the global setting. */
export interface LoadConfig {
  ctx?: number;
  gpu_layers?: number;
  flash_attn?: "auto" | "on" | "off";
  cache_type_k?: string;
  cache_type_v?: string;
  parallel?: number;
  vision?: boolean;
  extra_args?: string;
  /** -b / -ub: evaluation batch sizes */
  batch?: number;
  ubatch?: number;
  /** false: KV cache in system RAM (--no-kv-offload) */
  kv_offload?: boolean;
  mlock?: boolean;
  /** false: --no-mmap */
  mmap?: boolean;
  /** MoE: expert weights of the first N layers on the CPU (all layers = --cpu-moe) */
  cpu_moe?: number;
  /** MoE: experts used per token */
  experts_used?: number;
  rope_freq_base?: number;
  rope_freq_scale?: number;
  kv_unified?: boolean;
  /** speculative decoding: draft model path (-md) and tokens per draft */
  draft_model?: string;
  draft_max?: number;
  /** PolyStrata --kv: fp16 | q8_0 | q4_0 | int8 | int8k | fp8 */
  kv?: string;
  threads?: number;
  tail_skip?: number;
  hip_value_split?: boolean;
  vram_pool?: boolean;
  /** PolyStrata --prompt-batch, --expert-swaps, --ram-experts-mib, --lock-experts; poly_draft false = --no-draft */
  prompt_batch?: number;
  expert_swaps?: number;
  ram_experts_mib?: number;
  lock_experts?: boolean;
  poly_draft?: boolean;
  /** which drafter guesses ahead (PolyStrata's "drafting"); replaces poly_draft */
  poly_drafting?: "auto" | "mtp" | "dflash2" | "off" | string;
  /** other strata-poly flags; each replaces the same flag in the profile */
  poly_extra_args?: string;
}

export interface Provider {
  id: string;
  name: string;
  base_url: string;
  api_key: string;
  model: string;
}

export interface HfModel {
  id: string;
  downloads: number;
  likes: number;
  /** "text-generation", "image-text-to-text" (vision)… */
  pipeline?: string;
  /** ISO date of the last update */
  updated?: string;
}
export type HfList = "recommended" | "trending" | "downloads" | "likes";
export interface HfPart { path: string; size: number }
export interface HfGroup { label: string; kind: "model" | "mmproj"; files: HfPart[]; total: number }
export interface HfProgress {
  id: string;
  state: "downloading" | "done" | "error" | "cancelled";
  file?: string; idx?: number; count?: number; done?: number; total?: number; error?: string; dir?: string;
}

export interface ModelEntry {
  id: string;
  name: string;
  arch: string;
  quant: string;
  size_bytes: number;
  ctx_train: number;
  moe: boolean;
  parts: string[];
  mmproj: string | null;
  engine: "polystrata" | "llama";
  auto_engine: "polystrata" | "llama";
  profile: string | null;
  /** PolyStrata: the KV format used when none is chosen */
  poly_kv?: string;
  /** PolyStrata: which of its two engines runs this model ("" = no profile); most load options are strata-poly's only */
  poly_engine?: "strata-poly" | "strata" | "";
  /** PolyStrata pictures: "has" (the profile reads them), "can" (Add image input works for it), or "" */
  poly_vision?: "has" | "can" | "";
  /** attention shape from the GGUF header (0 = unknown), for the KV cache estimate */
  kv?: KvShape;
  /** MoE: experts per layer and used per token (0 = dense / unknown) */
  experts?: number;
  experts_used?: number;
}

export interface KvShape {
  layers: number;
  heads: number;
  kv_heads: number;
  embd: number;
  key_len: number;
  value_len: number;
  /** hybrid models: only every n-th layer has a KV cache */
  full_attn_every: number;
  /** with sliding-window layers or a layer loop: layer runs caching the whole context / only the last `swa_window` tokens */
  full_apps?: number;
  swa_apps?: number;
  swa_window?: number;
  swa_key_len?: number;
  swa_value_len?: number;
}

export interface LlamaAsset { variant: string; name: string; size: number; url: string; digest: string; extra?: LlamaAsset | null }
export interface LlamaRelease { tag: string; published: string; assets: LlamaAsset[]; recommended: string }
export interface LlamaBuild { tag: string; variant: string; dir: string; server: string; managed: boolean; active: boolean }
export interface PolyInstall { dir: string; version: string | null; git: boolean; profiles: number }

/* PolyStrata's model store (its own catalog and setup, through its MCP server) */
export interface PolySize {
  model: string; about: string; download_gb: number; ram_needed_gb: number; experimental: boolean; images: boolean;
  /** PolyStrata's own verdict for this PC; null when it couldn't check the hardware */
  on_this_pc: "fits" | "may run slower" | string | null;
  installed: boolean; id: string; engine_min: string | null;
}
export interface PolyFamily { family: string; title: string; about: string; experimental: boolean; images: boolean; sizes: PolySize[] }
export interface PolyRecommendation { family?: string; model?: string; title?: string; context?: number; download_gb?: number; why?: string; notes?: string[] }
export interface PolyCatalog {
  summary: string; families: PolyFamily[]; contexts: number[]; context_note?: string;
  recommendation: PolyRecommendation | null;
  this_pc?: { ram_gb?: number; gpus?: { name: string; vram_gb: number; vendor?: string }[] };
}
export interface PolyInstallArgs { family: string; model: string; context?: number; vision?: string; data_dir?: string; gguf_dir?: string; drafter?: "mtp" | "dflash2"; mtp?: "on" | "off" }
export interface VisionPlan {
  can_add: boolean;
  has_vision: boolean;
  arch: string;
  reason: string;
  mmproj_gb: number;
  mmproj_present: boolean;
  reader_present: boolean;
  can_build: boolean;
}

export interface PolyVision {
  available: boolean;
  backend: string;
  /** in words: what the engine has, or why pictures stay off */
  reason: string;
}

export interface PolyInspect {
  supported: boolean;
  verdict: string;
  details: string;
  target: string;
}

export interface PolyPlan {
  title: string; family: string; model: string; context: number; images: string; download_gb: number;
  download_left_gb: number | null; files_complete: boolean | null; partly_downloaded: boolean; ram: string | null;
  data_folder: string; model_folder: string; disk_free_gb: number | null; disk_needed_gb: number; disk_short: string | null;
  already_installed: boolean; takes: string; note?: string; license?: string; experimental?: boolean;
}
export interface PolyJob {
  running: boolean; started?: string; model?: string; family?: string; step?: string | null;
  download?: { file: string; done_gb: number; total_gb: number; percent: number };
  parts?: { kind: string; name: string; done_gb: number; total_gb: number; state: string }[];
  label?: string; phase?: string; result: string; error?: string; exit_code?: number; last_lines?: string[];
  /** Harness is installing the engine itself, between two runs of PolyStrata's setup */
  fixing?: boolean;
}
export interface PolyRelease { tag: string; published: string; url: string }
export interface RuntimeProgress {
  job: "llama" | "polystrata";
  state: "downloading" | "unpacking" | "checking" | "running" | "done" | "error";
  msg?: string;
  done?: number;
  total?: number;
  server?: string;
}

/** What the platform really enforces for shell commands (see src-tauri/src/sandbox.rs). */
export interface SandboxCapabilities {
  process_limit: boolean;
  memory_limit: boolean;
  /** writes limited to the workspace by the operating system, not only by Harness's own checks */
  confines_writes: boolean;
}

export interface MemInfo {
  gpu: string;
  vram_total: number;
  /** what Windows lets an app use now; other apps' use is already taken off */
  /** what a new load can use: free now plus what the running engine holds */
  vram_free: number;
  ram_total: number;
  ram_free: number;
  /** of the free amounts, what the running engine holds now: loading a model stops it first (0 = none running) */
  engine_vram?: number;
  engine_ram?: number;
  /** physical cores and logical processors (0 = unknown) */
  cpu_cores: number;
  cpu_threads: number;
}

export interface EngineStatus {
  state: "idle" | "loading" | "ready" | "error";
  engine: string;
  model_id: string;
  model_name: string;
  port: number;
  base_url: string;
  error: string;
  uptime_secs: number;
  /** the loaded model can read images (an image projector is loaded); absent from older backends */
  vision?: boolean;
  /** the context window the loaded model was started with (0 = unknown) */
  ctx?: number;
}

export interface ToolCall {
  id: string;
  type: "function";
  function: { name: string; arguments: string };
}

export interface Msg {
  /** "summary": earlier messages compacted into a briefing; only the model sees it as a user message */
  role: "user" | "assistant" | "tool" | "summary";
  content: string | null;
  reasoning_content?: string;
  tool_calls?: ToolCall[];
  tool_call_id?: string;
  name?: string;
  ui?: {
    ok?: boolean;
    tok_s?: number;
    tokens?: number;
    attachments?: string[];
    /** submit_plan result: the plan document saved in the workspace, and how it was approved */
    plan_doc?: { title: string; path: string; rel: string; state?: "auto" | "step" | "build" };
    /** user messages sent by an approval button: shown as a short marker instead of the instruction text */
    approval?: { mode: "auto" | "step" | "build"; title?: string; path?: string; rel?: string };
    /** user messages sent while the model was working (steering it mid-run) */
    nudge?: boolean;
    /** user messages that start with "/name": the skill the model is told to load first */
    skill?: string;
    /** notes the app adds for the model: "instructions" (project instructions changed), "bg" (a background task ended) */
    notice?: "instructions" | "bg" | string;
    /** the file a notice is about */
    file?: string;
    /** user messages: attached pictures as data URLs */
    images?: string[];
    /** stopped by the user (partial answer, or a tool that never ran) */
    cancelled?: boolean;
    /** tool run time */
    ms?: number;
    /** prompt size and KV-cache reuse for the turn that produced this message */
    prompt_tokens?: number;
    /** the context window that turn ran in (0 or missing: unknown) */
    ctx?: number;
    cache_n?: number;
    prompt_ms?: number;
    /** user messages: restore point for file changes made while answering it */
    checkpoint_id?: string;
    /** tool messages: the file change this tool made */
    change?: FileChange;
    /** tool messages: output replaced by a stub in prompts to save context */
    elided?: boolean;
    /** update_plan results: the checklist */
    plan?: PlanStep[];
    /** summary messages: the user's requests kept verbatim, and how many messages were folded in */
    requests?: string[];
    covered?: number;
  };
}

export interface PlanStep {
  step: string;
  status: "pending" | "in_progress" | "done";
}

export interface FileChange {
  path: string;
  kind: "edit" | "create" | "overwrite" | "append" | "move" | "delete";
  added?: number;
  removed?: number;
  diff?: string;
}

/** A file tool asking to use a path outside the workspace. */
export interface OutsidePreview {
  kind: "outside";
  path: string;
}

/** A tool of an MCP server that asks without a diff or command to show (only the warning). */
export interface McpPreview {
  kind: "mcp";
}

/** What a permission prompt shows: the change or command, and why it asks (a protection), if it says. */
export type PermPreview = (FileChange | ShellPreview | OutsidePreview | McpPreview) & {
  warn?: string;
  /** no "always allow" choices: outside the workspace or destructive, decided call by call */
  noscope?: boolean;
};

export interface ShellPreview {
  kind: "shell";
  command: string;
  /** matches a built-in destructive pattern: always asks */
  dangerous: boolean;
  /** suggested allow-list entries, one per line, e.g. "git status"; empty when none would help */
  prefix: string;
}

export type PermScope = "once" | "chat" | "workspace" | "prefix";

export interface Branch {
  /** index of the first message that was replaced */
  at: number;
  created: number;
  messages: Msg[];
}

export interface Chat {
  id: string;
  title: string;
  updated: number;
  messages: Msg[];
  /** the folder the chat belongs to (its chats are kept in <folder>\.harness\chats); empty: none yet, or the app's own */
  workspace?: string;
  /** this chat's prompt cache on disk: "on", "off", or missing to follow Settings → Server */
  kv_cache?: "on" | "off";
  /** conversation tails replaced by restoring or editing an earlier message */
  branches?: Branch[];
}

export interface PlanItem {
  path: string;
  action: "restore" | "delete" | "recreate" | "none" | "skip";
  conflict: boolean;
  added: number;
  removed: number;
}

export interface ChatSummary {
  id: string;
  title: string | null;
  updated: number;
  /** the folder whose store holds it ("" for the app's own) */
  folder?: string;
}

export interface OpenFile {
  path: string;
  text: string;
  version: string;
  size: number;
  crlf: boolean;
  bom: boolean;
  encoding: string;
  readonly: boolean;
}

export interface FsEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  /** matched by the workspace .gitignore */
  ignored?: boolean;
}

export interface Preview {
  text: string;
  truncated: boolean;
  binary: boolean;
  size: number;
}

export interface McpTool {
  name: string;
  description: string;
}
export interface McpServer {
  name: string;
  transport: string;
  state: "connecting" | "ready" | "error" | "disabled" | "idle";
  error: string;
  tools: McpTool[];
  /** started only when the agent asks (Settings → MCP → Browser), "idle" until then */
  lazy: boolean;
  summary: string;
  pid: number;
  idle_minutes: number;
}

export interface RunArgs {
  run_id: string;
  chat_id: string;
  messages: Msg[];
  workspace: string;
  system_prompt: string;
  temperature: number;
  max_turns: number;
  auto_approve: boolean;
  use_tools: boolean;
  extra?: Record<string, unknown>;
  checkpoint_id?: string;
  /** "plan": read-only tools, the plan is saved for approval */
  mode?: "plan" | "ask";
  run_mode?: RunMode;
  /** this chat's prompt cache on disk ("on", "off"); missing follows the setting */
  kv_cache?: "on" | "off";
}

/** Commands in Agent mode, as in Cursor: ask every time, run the allow list, or run everything. */
export type RunMode = "ask" | "allowlist" | "auto";

export type AgentEvent = { run_id: string } & (
  | { type: "delta"; kind: "content" | "reasoning"; text: string }
  | { type: "message"; message: Msg }
  | { type: "tool_progress"; name: string; chars: number }
  | { type: "tool_start"; call_id: string; name: string; args: unknown }
  | { type: "permission"; call_id: string; name: string; args: unknown; preview?: PermPreview | null }
  | { type: "ask"; call_id: string; question: string; options: string[] }
  | { type: "tool_result"; call_id: string; ok: boolean; output: string; ms?: number; change?: FileChange | null }
  | { type: "pruned"; call_ids: string[] }
  | { type: "summarized"; message: Msg; keep_tail: number }
  | {
      type: "usage";
      tokens: number;
      secs: number;
      tok_s: number;
      prompt_tokens?: number | null;
      prompt_n?: number | null;
      prompt_ms?: number | null;
      cache_n?: number | null;
      ctx?: number;
    }
  | { type: "first_token"; ms: number }
  | { type: "retry"; attempt: number; max: number; wait_ms: number; reason: string }
  | { type: "notice"; text: string }
  | { type: "done"; reason: "done" | "cancelled" | "max_turns" | "length" | string }
  | { type: "error"; message: string }
);

export interface Usage {
  tokens: number;
  tok_s: number;
  prompt_tokens?: number | null;
  prompt_n?: number | null;
  prompt_ms?: number | null;
  cache_n?: number | null;
  ctx?: number;
}

export interface LogEntry {
  seq: number;
  ts: number;
  level: "debug" | "info" | "warn" | "error";
  source: string;
  msg: string;
  run_id?: string;
  data?: unknown;
}

export interface RunSummary {
  run_id: string;
  chat_id: string;
  started: number;
  ms: number;
  reason: string;
  error?: string | null;
  model?: string;
  engine?: string;
  ctx?: number;
  tier?: string;
  turns: number;
  tool_calls: number;
  tool_errors: number;
  prompt_tokens: number;
  cached_tokens: number;
  completion_tokens: number;
  prompt_ms: number;
}

export type TraceEvent = { kind: string; t: number } & Record<string, unknown>;

export interface EvalScenario {
  id: string;
  name: string;
  prompt: string;
  /** programs the scenario runs to check the result (python, node) */
  needs?: string[];
  /** false when one of them is not installed: the scenario is skipped */
  available?: boolean;
}
export interface EvalResult {
  scenario: string;
  name: string;
  passed: boolean;
  detail: string;
  ms: number;
  end: string;
  turns: number;
  tool_calls: number;
  tool_errors: number;
  edit_failures: number;
  rewrites: number;
  recovered: number;
  completion_tokens: number;
  /** checks of its own work the harness ran before the agent finished */
  checks?: number;
}
export interface EvalBatch {
  id: string;
  started: number;
  ms: number;
  model: string;
  engine: string;
  ctx: number;
  passed: number;
  total: number;
  cancelled: boolean;
  /** whether the code map was on for this batch (missing in batches from older versions) */
  code_map?: boolean;
  /** whether the agent checked its own work before finishing in this batch (missing in older batches) */
  verify?: boolean;
  results: EvalResult[];
  /** scenarios left out because a program they need is not installed */
  skipped?: { scenario: string; needs: string[] }[];
}
export interface EvalProgress { batch: string; index: number; total: number; scenario: string; status: "running" | "done"; result?: EvalResult }

export interface ChatHit { id: string; title: string; updated: number; snippet: string; folder?: string }
/** A colour theme published on Open VSX. `icon` is a data: URL or empty. */
export interface CatalogEntry { id: string; name: string; publisher: string; description: string; downloads: number; version: string; download: string; icon: string }
export interface CatalogPage { total: number; entries: CatalogEntry[] }
/** An agent skill: a folder with a SKILL.md. `source`: built-in, installed (from Settings), personal (~/.agents/skills) or project. */
export interface SkillInfo { name: string; description: string; dir: string; source: "built-in" | "installed" | "personal" | "project"; enabled: boolean }

export const api = {
  settingsGet: () => invoke<Settings>("settings_get"),
  settingsSet: (settings: Settings) => invoke<void>("settings_set", { settings }),
  /** merge only these fields into the saved settings; returns the result */
  settingsPatch: (patch: Partial<Settings>) => invoke<Settings>("settings_patch", { patch }),
  chatList: (all?: boolean) => invoke<ChatSummary[]>("chat_list", { all }),
  chatLoad: (id: string, folder?: string) => invoke<Chat>("chat_load", { id, folder }),
  /** chats containing every word (title, messages, changed files), newest first */
  chatSearch: (query: string, all?: boolean) => invoke<ChatHit[]>("chat_search", { query, all }),
  chatSave: (id: string, chat: Chat) => invoke<void>("chat_save", { id, chat }),
  chatDelete: (id: string, folder?: string) => invoke<void>("chat_delete", { id, folder }),
  chatRename: (id: string, title: string, folder?: string) => invoke<void>("chat_rename", { id, title, folder }),
  saveTextFile: (path: string, text: string) => invoke<void>("save_text_file", { path, text }),
  modelsScan: () => invoke<ModelEntry[]>("models_scan"),
  engineStatus: () => invoke<EngineStatus>("engine_status"),
  engineLog: (lines = 150) => invoke<string[]>("engine_log", { lines }),
  /** `config` = this load's options; without it the model's remembered options (or the global settings) are used */
  engineLoad: (modelId: string, engine?: string, config?: LoadConfig) =>
    invoke<void>("engine_load", { modelId, engine, config }),
  memInfo: () => invoke<MemInfo>("mem_info"),
  /** which shell limits this platform really enforces */
  sandboxCapabilities: () => invoke<SandboxCapabilities>("sandbox_capabilities"),
  /** one search with this key (unsaved), or the saved one; resolves to a short report */
  webTest: (key?: string) => invoke<string>("web_test", { key }),
  llamaLatest: () => invoke<LlamaRelease>("llama_latest"),
  llamaBuilds: () => invoke<LlamaBuild[]>("llama_builds"),
  llamaInstall: (tag: string, variant: string, activate: boolean) => invoke<string>("llama_install", { tag, variant, activate }),
  llamaRemove: (dir: string) => invoke<void>("llama_remove", { dir }),
  llamaVersion: (server: string) => invoke<string>("llama_version", { server }),
  polystrataLatest: () => invoke<PolyRelease>("polystrata_latest"),
  polystrataInstalls: () => invoke<PolyInstall[]>("polystrata_installs"),
  polystrataUpdate: (dir: string, tag: string) => invoke<void>("polystrata_update", { dir, tag }),
  polystrataInstall: (dir: string, tag: string) => invoke<void>("polystrata_install", { dir, tag }),
  polyInspect: (dir: string, model: string) => invoke<PolyInspect>("poly_inspect", { dir, model }),
  /** vision: "yes" asks setup for the CPU image reader (only sent when the engine has one), "no" for text only */
  polyCustomSetup: (dir: string, model: string, vision?: "yes" | "no") => invoke<void>("poly_custom_setup", { dir, model, vision }),
  /** can this PolyStrata read pictures (on the CPU)? */
  polyVisionPlan: (dir: string, model: string) => invoke<VisionPlan>("poly_vision_plan", { dir, model }),
  polyAddVision: (dir: string, model: string) => invoke<void>("poly_add_vision", { dir, model }),
  polyVisionSupport: (dir: string) => invoke<PolyVision>("poly_vision_support", { dir }),
  kvDiskInfo: () => invoke<KvDiskInfo>("kv_disk_info"),
  kvDiskClear: () => invoke<number>("kv_disk_clear"),
  /** delete the saved prompt cache of one chat */
  kvChatClear: (id: string) => invoke<void>("kv_chat_clear", { id }),
  codeDefs: (name: string) => invoke<CodeLoc[]>("code_defs", { name }),
  codeRefs: (name: string) => invoke<CodeLoc[]>("code_refs", { name }),
  agentRuns: () => invoke<AgentRun[]>("agent_runs"),
  agentRunOutput: (id: string, max?: number) => invoke<string>("agent_run_output", { id, max }),
  agentRunStop: (id: string) => invoke<void>("agent_run_stop", { id }),
  termOpen: (cwd?: string) => invoke<{ id: string; shell: string; cwd: string }>("term_open", { cwd }),
  termWrite: (id: string, line: string) => invoke<void>("term_write", { id, line }),
  termKill: (id: string) => invoke<void>("term_kill", { id }),
  runtimeCancel: () => invoke<void>("runtime_cancel"),
  /** frosted-glass window: let Windows blur the desktop behind the app; true when it is active */
  /** "own" (the app's tint), "system" (Windows' backdrop) or "none" */
  windowGlass: (on: boolean, opts: { ownTint?: boolean; color?: string; strength?: number } = {}) =>
    invoke<"own" | "system" | "none">("window_glass", { on, ...opts }),
  /** fresh: start PolyStrata's model store again, so it looks at the GPUs and RAM anew */
  polyCatalog: (dir: string, fresh = false) => invoke<PolyCatalog>("poly_catalog", { dir, fresh }),
  polyInstallPlan: (dir: string, args: PolyInstallArgs) => invoke<{ summary: string; plan: PolyPlan }>("poly_install_plan", { dir, args }),
  polyInstallStart: (dir: string, args: PolyInstallArgs) => invoke<{ summary: string }>("poly_install_start", { dir, args }),
  polyInstallStatus: (dir: string) => invoke<{ install: PolyJob | null; summary: string }>("poly_install_status", { dir }),
  /** true = PolyStrata's engine is now in place: start the install again */
  polyEngineRepair: (dir: string) => invoke<boolean>("poly_engine_repair", { dir }),
  polyInstallCancel: (dir: string) => invoke<{ summary: string }>("poly_install_cancel", { dir }),
  engineUnload: () => invoke<void>("engine_unload"),
  hfSearch: (query: string) => invoke<HfModel[]>("hf_search", { query }),
  hfBrowse: (list: HfList) => invoke<HfModel[]>("hf_browse", { list }),
  hfFiles: (repo: string) => invoke<HfGroup[]>("hf_files", { repo }),
  hfDownload: (repo: string, files: HfPart[], destDir: string) => invoke<string>("hf_download", { repo, files, destDir }),
  hfCancel: (id: string) => invoke<void>("hf_cancel", { id }),
  providerModels: (baseUrl: string, apiKey: string) => invoke<string[]>("provider_models", { baseUrl, apiKey }),
  agentRun: (args: RunArgs) => invoke<void>("agent_run", { args }),
  bgList: (chatId: string) => invoke<BgTask[]>("bg_list", { chatId }),
  bgStop: (id: string) => invoke<string>("bg_stop", { id }),
  /** ended tasks' results no run has given the model yet (each is handed out once) */
  bgTake: (chatId: string) => invoke<Msg[]>("bg_take", { chatId }),
  agentCancel: (runId: string) => invoke<void>("agent_cancel", { runId }),
  /** a note for a running run, read before its next step; rejects when the run has ended */
  kvChatSaved: (id: string) => invoke<SavedCache | null>("kv_chat_saved", { id }),
  agentNudge: (runId: string, text: string, skill: string | null = null) => invoke<void>("agent_nudge", { runId, text, skill }),
  /** the answer to a question the model asked with ask_user */
  askReply: (callId: string, answer: string) => invoke<void>("ask_reply", { callId, answer }),
  permissionReply: (callId: string, chatId: string, tool: string, allow: boolean, scope: PermScope, workspace: string, prefix?: string) =>
    invoke<void>("permission_reply", { callId, chatId, tool, allow, always: scope === "chat", scope, workspace, prefix }),
  checkpointPlan: (chatId: string, ids: string[]) => invoke<PlanItem[]>("checkpoint_plan", { chatId, ids }),
  checkpointRestore: (chatId: string, ids: string[], force: boolean) =>
    invoke<{ undo_id: string; restored: string[] }>("checkpoint_restore", { chatId, ids, force }),
  checkpointUndo: (chatId: string, undoId: string) => invoke<string[]>("checkpoint_undo", { chatId, undoId }),
  checkpointDiff: (chatId: string, ids: string[], path: string) => invoke<string>("checkpoint_diff", { chatId, ids, path }),
  checkpointFileBase: (chatId: string, ids: string[], path: string) => invoke<string | null>("checkpoint_file_base", { chatId, ids, path }),
  checkpointRevertFile: (chatId: string, ids: string[], path: string) => invoke<void>("checkpoint_revert_file", { chatId, ids, path }),
  checkpointTouched: (chatId: string, ids: string[]) => invoke<Record<string, number>>("checkpoint_touched", { chatId, ids }),
  logsTail: (limit?: number, after?: number) => invoke<LogEntry[]>("logs_tail", { limit, after }),
  logsClear: () => invoke<void>("logs_clear"),
  logsExport: (dest: string) => invoke<number>("logs_export", { dest }),
  logsOpenDir: () => invoke<void>("logs_open_dir"),
  traceList: (limit?: number, chatId?: string) => invoke<RunSummary[]>("trace_list", { limit, chatId }),
  traceGet: (runId: string) => invoke<{ summary: RunSummary; events: TraceEvent[] }>("trace_get", { runId }),
  evalList: () => invoke<EvalScenario[]>("eval_list"),
  /** codeMap, verify: force the code map / the check of its own work on or off for this batch; undefined follows the setting */
  evalRun: (ids?: string[], codeMap?: boolean, verify?: boolean) => invoke<EvalBatch>("eval_run", { ids, codeMap, verify }),
  evalCancel: () => invoke<void>("eval_cancel"),
  evalResults: (limit?: number) => invoke<EvalBatch[]>("eval_results", { limit }),
  mcpStatus: () => invoke<McpServer[]>("mcp_status"),
  mcpGetConfig: () => invoke<string>("mcp_get_config"),
  mcpSaveConfig: (text: string) => invoke<void>("mcp_save_config", { text }),
  mcpReload: () => invoke<void>("mcp_reload"),
  mcpStop: (name: string) => invoke<void>("mcp_stop", { name }),
  playwrightPreset: (headless: boolean, isolated: boolean) => invoke<Record<string, unknown>>("playwright_preset", { headless, isolated }),
  fsList: (path: string) => invoke<FsEntry[]>("fs_list", { path }),
  /** workspace files matching letters in order ("eng" finds app/engine.py), best first */
  fsFind: (query: string, limit?: number) => invoke<{ path: string; rel: string }[]>("fs_find", { query, limit }),
  skillsList: (workspace: string) => invoke<SkillInfo[]>("skills_list", { workspace }),
  /** names of the skills installed */
  skillInstall: (url: string) => invoke<string[]>("skill_install", { url }),
  skillRemove: (dir: string) => invoke<null>("skill_remove", { dir }),
  skillReveal: (workspace: string, dir: string) => invoke<null>("skill_reveal", { workspace, dir }),
  themeCatalog: (query: string, offset: number) => invoke<CatalogPage>("theme_catalog", { query, offset }),
  /** The .vsix package's bytes */
  themeDownload: (url: string) => invoke<ArrayBuffer>("theme_download", { url }),
  fsRead: (path: string) => invoke<Preview>("fs_read", { path }),
  fsOpen: (path: string) => invoke<OpenFile>("fs_open", { path }),
  fsSave: (path: string, text: string, expectedVersion?: string) => invoke<{ version: string }>("fs_save", { path, text, expectedVersion }),
  fsCreate: (path: string, isDir: boolean) => invoke<string>("fs_create", { path, isDir }),
  fsRename: (from: string, to: string) => invoke<string>("fs_rename", { from, to }),
  fsDelete: (path: string) => invoke<void>("fs_delete", { path }),
  fsWatch: () => invoke<void>("fs_watch"),
  fsReveal: (path: string) => invoke<void>("fs_reveal", { path }),
};

export const onAgentEvent = (cb: (e: AgentEvent) => void) => listen<AgentEvent>("agent-event", (e) => cb(e.payload));
export const onEvalProgress = (cb: (e: EvalProgress) => void) => listen<EvalProgress>("eval-progress", (e) => cb(e.payload));
export const onFsChanged = (cb: (paths: string[]) => void) => listen<string[]>("fs-changed", (e) => cb(e.payload));
export const onLogBatch = (cb: (e: LogEntry[]) => void) => listen<LogEntry[]>("log-batch", (e) => cb(e.payload));
export const onHfProgress =(cb: (e: HfProgress) => void) => listen<HfProgress>("hf-progress", (e) => cb(e.payload));
export const onRuntimeProgress = (cb: (e: RuntimeProgress) => void) => listen<RuntimeProgress>("runtime-progress", (e) => cb(e.payload));
export const onEvent = (name: string, cb: () => void) => listen(name, () => cb());
export const onBgTask = (cb: (e: { chat_id: string; id: string; state: "running" | "done" }) => void) =>
  listen<{ chat_id: string; id: string; state: "running" | "done" }>("bg-task", (e) => cb(e.payload));

/** The prompt cache on disk: where, which drive, whether it is on for the loaded model and why, and what it costs. */
export interface KvDiskInfo {
  mode: string;
  dir: string;
  drive: "ssd" | "hdd" | "unknown";
  drive_name: string;
  decision: { on: boolean; reason: string };
  used_bytes: number;
  written_bytes: number;
  max_gb: number;
  prefill_tok_s: number | null;
  disk_tok_s: number | null;
}

/** A place in the workspace the code map found: a definition, or a use of a name. */
export interface CodeLoc {
  path: string;
  rel: string;
  /** 1-based */
  line: number;
  /** function, method, class… or "reference" */
  kind: string;
  name: string;
  text: string;
  parent: string | null;
}

/** A shell command the agent is running or ran lately, in any chat (foreground: it waits; background: it keeps going). */
export interface AgentRun {
  id: string;
  chat_id: string;
  command: string;
  kind: "foreground" | "background";
  running: boolean;
  exit_code: number | null;
  stopped: boolean;
  started_ms: number;
  secs: number;
}
export const onAgentRun = (cb: () => void) => listen("agent-run", () => cb());

/** A background command the model started (run_shell with background=true). */
export interface BgTask { id: string; command: string; running: boolean; exit_code: number | null; stopped: boolean; started_ms: number; secs: number; delivered: boolean }

export function fmtBytes(n: number): string {
  if (n >= 1 << 30) return (n / 2 ** 30).toFixed(1) + " GB";
  if (n >= 1 << 20) return (n / 2 ** 20).toFixed(0) + " MB";
  return (n / 1024).toFixed(0) + " KB";
}
