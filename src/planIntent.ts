// Does the user's message ask for a plan? Then the model plans first (read-only, the plan saved as a document to
// approve) whichever mode is selected, instead of starting the work. A rule, not a model call: small local models
// are not reliable at deciding this themselves.

const MAKE = "(?:make|create|write|draft|give|prepare|outline|propose|produce|put together|come up with|sketch)";

const PATTERNS: RegExp[] = [
  // "plan the login feature", "/plan add dark mode", "please plan this"
  /^\s*(?:please\s+)?\/?plan\b/i,
  // "make me a plan", "create a detailed implementation plan", "write an outline plan"
  new RegExp(`\\b${MAKE}\\s+(?:me\\s+|us\\s+)?(?:a|an|some|my|the)?\\s*(?:[\\w-]+\\s+){0,3}plan\\b(?![./\\\\]\\w)`, "i"),
  // "can you plan this", "let's plan the refactor"
  /\b(?:can|could|would|will)\s+you\s+(?:please\s+)?plan\b/i,
  /\blet'?s\s+plan\b/i,
  // "I need a plan for ...", "we want a step-by-step plan"
  /\b(?:i|we)\s+(?:need|want)\s+(?:a|an)\s+(?:[\w-]+\s+){0,3}plan\b/i,
];

/** True when the message asks the model to make a plan (not to carry one out, explain one, or edit a plan file). */
export function wantsPlan(text: string): boolean {
  const t = text.trim();
  if (!t) return false;
  return PATTERNS.some((p) => p.test(t));
}
