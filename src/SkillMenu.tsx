// The list that opens when a message starts with "/": pick a skill for the model to use.
import { useEffect, useRef, useState } from "preact/hooks";
import { api, type SkillInfo } from "./api";
import { applySkill, matchSkills, slashAt } from "./skillCommand";
import { settings } from "./state";

/** Finds skills for the "/word" at the start of the message. Same shape as useMention. */
export function useSkillMenu(text: string, caret: number) {
  const at = slashAt(text, caret);
  const typing = !!at;
  const q = at?.query ?? "";
  const ws = settings.value?.workspace ?? "";
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [sel, setSel] = useState(0);
  const [closed, setClosed] = useState(false);
  // read when the "/" is typed, so a skill added a moment ago is there
  useEffect(() => {
    if (!typing) {
      setClosed(false);
      return;
    }
    let alive = true;
    void api.skillsList(ws).then((r) => alive && setSkills(r)).catch(() => alive && setSkills([]));
    return () => {
      alive = false;
    };
  }, [typing, ws]);
  useEffect(() => setSel(0), [q, typing]);
  const items = at ? matchSkills(skills, q) : [];
  return {
    items, sel: Math.min(sel, Math.max(0, items.length - 1)),
    open: typing && items.length > 0 && !closed,
    move: (d: number) => setSel((s) => (s + d + items.length) % items.length),
    close: () => setClosed(true),
    pick: (i: number) => (at && items[i] ? applySkill(text, at, items[i].name) : null),
  };
}

export function SkillMenu({ items, sel, onPick }: { items: SkillInfo[]; sel: number; onPick: (i: number) => void }) {
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => list.current?.querySelector(".on")?.scrollIntoView({ block: "nearest" }), [sel]);
  return (
    <div class="mention-menu">
      <div class="skill-pick" role="listbox" aria-label="Use a skill" ref={list}>
        {items.map((s, i) => (
          <button
            key={s.name}
            role="option"
            aria-selected={i === sel}
            class={`mention-item ${i === sel ? "on" : ""}`}
            title={s.description}
            // mousedown, so the message box keeps its focus and caret
            onMouseDown={(e) => {
              e.preventDefault();
              onPick(i);
            }}
          >
            <span class="mention-name">/{s.name}</span>
            <span class="mention-dir ellipsis">{s.description}</span>
          </button>
        ))}
      </div>
      <div class="mention-hint hint small">↑↓ to choose · Enter or Tab picks the skill · Esc closes</div>
    </div>
  );
}
