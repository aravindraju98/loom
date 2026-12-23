// Settings → Skills: agent skills (the open Agent Skills format: a folder with a SKILL.md). The agent sees each
// skill's name and description and loads its instructions only when a task calls for it.
import { useEffect, useState } from "preact/hooks";
import { api } from "./api";
import type { SkillInfo } from "./api";
import { saveSettings, settings, toast } from "./state";
import { confirmDialog } from "./ui/Confirm";

const SOURCE: Record<SkillInfo["source"], [string, string]> = {
  "built-in": ["Built in", "Comes with Harness"],
  installed: ["Installed", "Installed from GitHub here"],
  personal: ["Yours", "From .agents/skills in your user folder, shared with other agents"],
  project: ["This project", "From .agents/skills or .claude/skills in the open folder"],
};

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function SkillsPanel() {
  const ws = settings.value?.workspace ?? "";
  const [skills, setSkills] = useState<SkillInfo[] | null>(null);
  const [url, setUrl] = useState("");
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState("");

  const refresh = () => api.skillsList(ws).then(setSkills).catch((e) => setError(errText(e)));
  useEffect(() => void refresh(), [ws]);

  const toggle = async (s: SkillInfo) => {
    const off = new Set(settings.value?.skills_off ?? []);
    if (s.enabled) off.add(s.name);
    else off.delete(s.name);
    if (await saveSettings({ skills_off: [...off] })) void refresh();
  };

  const install = async () => {
    const u = url.trim();
    if (!u) return;
    setInstalling(true);
    try {
      const names = await api.skillInstall(u);
      setUrl("");
      toast(`Installed ${names.map((n) => `"${n}"`).join(", ")}. The agent can use ${names.length === 1 ? "it" : "them"} from the next message.`, "success");
      await refresh();
    } catch (e) {
      toast(`Could not install: ${errText(e)}`, "error");
    } finally {
      setInstalling(false);
    }
  };

  const remove = async (s: SkillInfo) => {
    if (!(await confirmDialog({ title: `Remove "${s.name}"?`, body: "Its folder is deleted. You can install it again from its GitHub link.", confirm: "Remove", danger: true }))) return;
    try {
      await api.skillRemove(s.dir);
      await refresh();
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <div class="settings-form skills-panel">
      <p class="hint">
        A skill is a folder of instructions (a <code>SKILL.md</code>) for a kind of task, sometimes with reference notes,
        templates and scripts. The agent sees each skill's name and description, and reads the full instructions only
        when your request matches, so skills cost little until used. Skills in the open Agent Skills format work here, the
        same ones Codex, Gemini CLI, Claude Code and others use.
      </p>

      <div class="section-title">Install from GitHub</div>
      <div class="row skill-install">
        <input type="url" placeholder="https://github.com/owner/repo" value={url} aria-label="GitHub link to a skill"
          onInput={(e) => setUrl((e.target as HTMLInputElement).value)}
          onKeyDown={(e) => { if (e.key === "Enter") void install(); }} />
        <button class="primary" disabled={installing || !url.trim()} onClick={() => void install()}>{installing ? "Installing…" : "Install"}</button>
      </div>
      <div class="hint small">
        A repository with a <code>SKILL.md</code> at its root, or a folder of skills (every skill in it is installed); a link to one
        folder (<code>…/tree/main/skills/name</code>) installs just that one. Skills tell the agent what to do and may include
        scripts: install ones you trust. The agent still asks before running anything.
      </div>

      <div class="section-title">Skills</div>
      {error && <div class="catalog-error">{error}</div>}
      {skills && !skills.length && <div class="hint">No skills yet.</div>}
      <div class="skill-list">
        {(skills ?? []).map((s) => (
          <div class={`skill-row ${s.enabled ? "" : "off"}`} key={s.dir}>
            <label class="skill-toggle" title={s.enabled ? "On: the agent may use it" : "Off: the agent does not see it"}>
              <input type="checkbox" role="switch" checked={s.enabled} onChange={() => void toggle(s)} aria-label={`Use ${s.name}`} />
            </label>
            <div class="skill-main">
              <div class="skill-head">
                <span class="skill-name">{s.name}</span>
                <span class="badge" title={SOURCE[s.source][1]}>{SOURCE[s.source][0]}</span>
              </div>
              <div class="skill-desc" title={s.description}>{s.description || "No description."}</div>
            </div>
            <div class="skill-actions">
              <button class="chip-btn" title={s.dir} onClick={() => void api.skillReveal(ws, s.dir).catch((e) => toast(errText(e), "error"))}>Show files</button>
              {s.source === "installed" && <button class="chip-btn danger-text" onClick={() => void remove(s)}>Remove</button>}
            </div>
          </div>
        ))}
      </div>
      <div class="hint small">
        To use one, start your message with / and pick it: "/icm-architect structure this folder". The model also picks
        one itself when a task fits. Your own skills go in
        <code> .agents/skills/</code> in your user folder (every project) or in a project.
      </div>
    </div>
  );
}
