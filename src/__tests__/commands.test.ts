import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ModelEntry, Msg, Settings } from "../api";
import { buildCommands, closePalette, commandMatch, commandText, openFileList, openPalette, palette, parseQuery, snippet, togglePalette } from "../commands";
import { agentMode, autoRun, chat, engine, models, restoreReq, runId, settings, thinking, touched } from "../state";
import { layout, tabs } from "../workbench/state";

const model = (id: string, name: string, over: Partial<ModelEntry> = {}): ModelEntry =>
  ({ id, name, arch: "qwen", quant: "Q4_K_M", size_bytes: 4 * 2 ** 30, ctx_train: 32768, moe: false, parts: [id], mmproj: null, engine: "llama", auto_engine: "llama", profile: null, ...over }) as ModelEntry;

const userMsg = (content: string, checkpoint?: string, ui: Msg["ui"] = {}): Msg => ({ role: "user", content, ui: { ...ui, checkpoint_id: checkpoint } }) as Msg;

const ids = () => buildCommands().map((c) => c.id);
const find = (id: string) => buildCommands().find((c) => c.id === id);

beforeEach(() => {
  settings.value = { workspace: "D:\\Projects\\app", recent_workspaces: ["D:\\Projects\\app", "D:\\Projects\\other", "E:\\Work\\third"] } as Settings;
  models.value = [model("m1", "Qwen3-30B"), model("m2", "gemma-3-12b", { engine: "polystrata" })];
  engine.value = { ...engine.value, state: "idle", model_id: "", model_name: "" };
  chat.value = { ...chat.value, messages: [] };
  touched.value = {};
  runId.value = null;
  tabs.value = [];
  closePalette();
});
afterEach(() => closePalette());

describe("parseQuery", () => {
  it("reads the prefix: nothing is files, > is commands, @ is attach", () => {
    expect(parseQuery("")).toEqual({ mode: "files", text: "" });
    expect(parseQuery("format")).toEqual({ mode: "files", text: "format" });
    expect(parseQuery(">plan")).toEqual({ mode: "commands", text: "plan" });
    expect(parseQuery(">  plan mode")).toEqual({ mode: "commands", text: "plan mode" });
    expect(parseQuery(">")).toEqual({ mode: "commands", text: "" });
    expect(parseQuery("@fmt")).toEqual({ mode: "attach", text: "fmt" });
    expect(parseQuery("@")).toEqual({ mode: "attach", text: "" });
  });

  it("only a leading prefix counts", () => {
    expect(parseQuery("a>b")).toEqual({ mode: "files", text: "a>b" });
    expect(parseQuery("mail@home")).toEqual({ mode: "files", text: "mail@home" });
  });
});

describe("opening and closing", () => {
  it("opens with the query it was given, and each opening is a new one", () => {
    openPalette(">");
    const first = palette.value!;
    expect(first.query).toBe(">");
    openPalette("");
    expect(palette.value!.id).not.toBe(first.id);
    closePalette();
    expect(palette.value).toBeNull();
  });

  it("the shortcuts toggle it: Ctrl+P files, Ctrl+Shift+P commands", () => {
    togglePalette(false);
    expect(palette.value?.query).toBe("");
    togglePalette(false);
    expect(palette.value).toBeNull();
    togglePalette(true);
    expect(palette.value?.query).toBe(">");
    togglePalette(true);
    expect(palette.value).toBeNull();
  });
});

describe("commandMatch", () => {
  const cmd = (title: string, group: string, detail?: string) => ({ id: title, title, group, detail, run: () => {} });

  it("finds by title and by group, in order and across words", () => {
    expect(commandMatch("plan", commandText(cmd("Plan mode", "Mode")))).not.toBeNull();
    expect(commandMatch("mode plan", commandText(cmd("Plan mode", "Mode")))).not.toBeNull();
    expect(commandMatch("model qwen", commandText(cmd("Load Qwen3", "Model")))).not.toBeNull();
    expect(commandMatch("pm", commandText(cmd("Plan mode", "Mode")))).not.toBeNull();
  });

  it("matches the detail only as typed, never as scattered letters", () => {
    const m = cmd("Load gemma", "Model", "Q5_K_M · 7.8 GB · PolyStrata");
    expect(commandMatch("polystrata", commandText(m))).not.toBeNull();
    expect(commandMatch("7.8", commandText(m))).not.toBeNull();
    expect(commandMatch("load polystrata", commandText(m))).not.toBeNull(); // one word in the title, one in the detail
    const other = cmd("Agent mode", "Mode", "edits files; commands follow auto-run");
    expect(commandMatch("load", commandText(other))).toBeNull(); // l, o, a, d all occur in the detail: that is not a match
  });

  it("puts a title match above a detail match, and reports positions only in the title and group", () => {
    const title = commandMatch("gem", commandText(cmd("Load gemma", "Model")))!;
    const detail = commandMatch("gem", commandText(cmd("Run build", "Task", "uses gem here")))!;
    expect(title.score).toBeGreaterThan(detail.score);
    expect(detail.positions).toEqual([]);
    expect(title.positions.every((p) => p < "Load gemma Model".length)).toBe(true);
  });

  it("matches everything when nothing is typed", () => {
    expect(commandMatch("", commandText(cmd("x", "y")))).toEqual({ score: 0, positions: [] });
  });
});

describe("what the palette offers", () => {
  it("always offers the basics, with their shortcuts", () => {
    const all = ids();
    for (const id of ["chat.new", "chat.focus", "view.chat", "view.explorer", "ws.open", "attach", "mode.agent", "mode.ask", "mode.plan", "autorun.ask", "autorun.allowlist", "autorun.auto", "thinking.on", "thinking.off", "thinking.auto", "settings.models", "settings.runtimes", "settings.permissions"]) {
      expect(all, id).toContain(id);
    }
    expect(find("ws.open")!.keys).toBe("Ctrl+O");
    expect(find("chat.focus")!.keys).toBe("Ctrl+L");
    expect(find("view.chat")!.keys).toBe("Ctrl+J");
    expect(new Set(all).size).toBe(all.length); // every id is unique
  });

  it("marks the choice in force: mode, auto-run, thinking", () => {
    const cur = () => buildCommands().filter((c) => c.current).map((c) => c.id).sort();
    expect(cur()).toContain("mode.agent");
    expect(cur()).toContain(`autorun.${autoRun.value}`);
    expect(cur()).toContain(`thinking.${thinking.value}`);
    find("mode.plan")!.run();
    expect(agentMode.value).toBe("plan");
    expect(cur()).toContain("mode.plan");
    expect(cur()).not.toContain("mode.agent");
    find("thinking.off")!.run();
    expect(thinking.value).toBe("off");
    find("mode.agent")!.run();
    thinking.value = "auto";
  });

  it("the layout commands say what they will do", () => {
    layout.value = { ...layout.value, chatOpen: true, explorerOpen: false };
    expect(find("view.chat")!.title).toMatch(/^Hide/);
    expect(find("view.explorer")!.title).toMatch(/^Show/);
    layout.value = { ...layout.value, chatOpen: true, explorerOpen: true };
  });

  it("lists the models that can be loaded, with an options alternative, and not the one that is loaded", () => {
    expect(ids()).toContain("model.load.m1");
    expect(ids()).toContain("model.load.m2");
    expect(ids()).not.toContain("model.unload");
    expect(find("model.load.m2")!.detail).toContain("PolyStrata");
    expect(find("model.load.m1")!.alt?.label).toMatch(/options/i);
    engine.value = { ...engine.value, state: "ready", model_id: "m1", model_name: "Qwen3-30B" };
    expect(ids()).not.toContain("model.load.m1");
    expect(ids()).toContain("model.load.m2");
    expect(find("model.unload")!.title).toBe("Unload Qwen3-30B");
  });

  it("lists recent folders except the open one", () => {
    const recents = buildCommands().filter((c) => c.id.startsWith("ws.recent."));
    expect(recents.map((c) => c.title)).toEqual(["Open other", "Open third"]);
    expect(recents[0].detail).toBe("D:\\Projects\\other");
  });

  it("offers a way back to each request that has a checkpoint, newest first", () => {
    chat.value = {
      ...chat.value,
      messages: [
        userMsg("first request", "cp1"),
        { role: "assistant", content: "done" } as Msg,
        userMsg("no checkpoint here"),
        userMsg("a steering note", "cp2", { nudge: true }),
        userMsg("second request, which is long enough that it has to be cut short somewhere in the middle of the text", "cp3"),
      ],
    };
    touched.value = { cp1: 2, cp3: 1 };
    const back = buildCommands().filter((c) => c.group === "Checkpoint");
    expect(back.map((c) => c.id)).toEqual(["restore.4", "restore.0"]);
    expect(back[0].title.startsWith("Go back to before: second request")).toBe(true);
    expect(back[0].title.endsWith("…")).toBe(true);
    expect(back[0].detail).toBe("1 file changed");
    expect(back[1].detail).toBe("2 files changed");
    back[1].run();
    expect(restoreReq.value).toEqual({ index: 0 });
    restoreReq.value = null;
  });

  it("offers no checkpoints, and a stop command, while a run is going", () => {
    chat.value = { ...chat.value, messages: [userMsg("a request", "cp1")] };
    expect(ids()).toContain("restore.0");
    expect(ids()).not.toContain("chat.stop");
    runId.value = "run-1";
    expect(ids()).not.toContain("restore.0");
    expect(ids()).toContain("chat.stop");
  });
});

describe("snippet", () => {
  it("is the first line, cut to length", () => {
    expect(snippet("fix the build\nand the tests")).toBe("fix the build");
    expect(snippet("\n\n  second line  ")).toBe("second line");
    expect(snippet("x".repeat(100), 10)).toBe("xxxxxxxxx…");
    expect(snippet("")).toBe("");
  });
});

describe("openFileList", () => {
  it("shows the open files, last opened first, as paths inside the folder", () => {
    tabs.value = [{ path: "D:\\Projects\\app\\src\\a.ts", preview: false }, { path: "D:\\Projects\\app\\b.md", preview: true }];
    expect(openFileList().map((f) => f.rel)).toEqual(["b.md", "src/a.ts"]);
    expect(openFileList()[0].path).toBe("D:\\Projects\\app\\b.md");
  });
});
