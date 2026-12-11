import { useEffect } from "preact/hooks";
import { DownloadPage } from "../HubPanel";
import { Icon } from "../icons";
import type { IconName } from "../icons";
import { LogsPanel } from "../LogsPanel";
import { McpPanel, ModelsPanel } from "../Panels";
import { AgentSettings, AppearanceSettings, PermissionSettings } from "../SettingsForms";
import { RuntimesPanel } from "../RuntimesPanel";
import { ServerPanel } from "../ServerPanel";
import { SkillsPanel } from "../SkillsPanel";
import { settingsOpen, settingsSection, unseenErrors } from "../state";
import type { SettingsSection } from "../state";

const SECTIONS: { id: SettingsSection; label: string; icon: IconName; blurb: string }[] = [
  { id: "models", label: "Models", icon: "cube", blurb: "Models on this PC and remote endpoints. Load one to chat." },
  { id: "download", label: "Download", icon: "download", blurb: "Get models: any GGUF from Hugging Face for llama.cpp, or the models PolyStrata supports." },
  { id: "runtimes", label: "Runtimes", icon: "layers", blurb: "The llama.cpp and PolyStrata versions models run on: update or switch them." },
  { id: "server", label: "Server", icon: "server", blurb: "Serve the loaded model as an OpenAI-compatible API, and llama.cpp options." },
  { id: "mcp", label: "MCP", icon: "plug", blurb: "Extra tools for the agent from MCP servers." },
  { id: "skills", label: "Skills", icon: "book", blurb: "Instructions the agent loads for particular kinds of task. Install more from GitHub." },
  { id: "appearance", label: "Appearance", icon: "palette", blurb: "Pick a theme, or make it your own: colours, corners, size and fonts, with a live preview." },
  { id: "agent", label: "Agent", icon: "wrench", blurb: "Engine paths, temperature, turn limit, system prompt and notifications." },
  { id: "permissions", label: "Permissions", icon: "check", blurb: "What the agent may do without asking." },
  { id: "logs", label: "Logs & evals", icon: "activity", blurb: "Live log, run traces and local-model evals." },
];

export function SettingsPage() {
  const sec = settingsSection.value;
  const cur = SECTIONS.find((s) => s.id === sec) ?? SECTIONS[0];
  const close = () => (settingsOpen.value = false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".modal-bg")) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  useEffect(() => {
    if (sec === "logs") unseenErrors.value = 0;
  }, [sec]);
  return (
    <div class="settings-page" role="region" aria-label="Settings">
      <nav class="settings-nav" aria-label="Settings sections">
        <button class="settings-back" onClick={close}><Icon name="back" size={14} /> Back to editor</button>
        <div class="settings-nav-title">Settings</div>
        {SECTIONS.map((s) => (
          <button key={s.id} class={`settings-link ${s.id === sec ? "on" : ""}`} aria-current={s.id === sec ? "page" : undefined} onClick={() => (settingsSection.value = s.id)}>
            <Icon name={s.icon} size={15} />
            <span class="grow">{s.label}</span>
            {s.id === "logs" && unseenErrors.value > 0 && <span class="count-badge">{unseenErrors.value}</span>}
          </button>
        ))}
      </nav>
      <main class="settings-main">
        <header class="settings-head">
          <h1>{cur.label}</h1>
          <p class="hint">{cur.blurb}</p>
        </header>
        <div class={`settings-body ${sec === "logs" || sec === "appearance" ? "wide" : ""}`}>
          {sec === "models" && <ModelsPanel />}
          {sec === "download" && <DownloadPage />}
          {sec === "runtimes" && <RuntimesPanel />}
          {sec === "server" && <ServerPanel />}
          {sec === "mcp" && <McpPanel />}
          {sec === "skills" && <SkillsPanel />}
          {sec === "appearance" && <AppearanceSettings />}
          {sec === "agent" && <AgentSettings />}
          {sec === "permissions" && <PermissionSettings />}
          {sec === "logs" && <LogsPanel />}
        </div>
      </main>
    </div>
  );
}
