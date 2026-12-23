// "/" at the start of a message picks an agent skill: "/frontend-design build a landing page".

/** The "/word" being typed at the very start of the message, or null. A path like /usr/bin is not one. */
export function slashAt(text: string, caret: number): { start: number; query: string } | null {
  const m = /^\/([^\s/]*)$/.exec(text.slice(0, caret));
  return m ? { start: 0, query: m[1] } : null;
}

/** Put the picked skill in place of the "/word". Returns the new text and caret. */
export function applySkill(text: string, at: { start: number; query: string }, name: string): { text: string; caret: number } {
  const ins = `/${name} `;
  // the caret may stand inside the word: the rest of the word goes too
  const rest = text.slice(at.start + 1 + at.query.length).replace(/^[^\s/]+/, "").replace(/^ /, "");
  return { text: ins + rest, caret: ins.length };
}

/** The skill a message starts with, or null. The longest name wins, since a name may hold spaces. */
export function skillIn(text: string, names: string[]): string | null {
  const t = text.trimStart().toLowerCase();
  if (!t.startsWith("/")) return null;
  const hits = names.filter((n) => t.startsWith(`/${n.toLowerCase()}`) && /^(\s|$)/.test(t.slice(n.length + 1)));
  return hits.sort((a, b) => b.length - a.length)[0] ?? null;
}

/** The message without its "/word", for guessing what is asked: a skill called "plan-trip" is not a wish for a plan. */
export function withoutCommand(text: string): string {
  return text.replace(/^\s*\/[^\s/]+(?=\s|$)/, "").trimStart();
}

/** Skills for the typed part: names that start with it first, then names that hold it. */
export function matchSkills<T extends { name: string; enabled: boolean }>(skills: T[], query: string): T[] {
  const q = query.toLowerCase();
  const on = skills.filter((s) => s.enabled && s.name.toLowerCase().includes(q));
  const starts = (s: T) => s.name.toLowerCase().startsWith(q);
  return [...on.filter(starts), ...on.filter((s) => !starts(s))];
}
