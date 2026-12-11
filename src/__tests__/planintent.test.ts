import { describe, expect, it } from "vitest";
import { wantsPlan } from "../planIntent";

describe("asking for a plan", () => {
  it("is recognised in the usual wordings", () => {
    for (const t of [
      "make me a plan to fix the formatBytes bug",
      "Create a detailed implementation plan for the login page",
      "write an outline plan for moving to Vite",
      "give me a step-by-step plan",
      "plan the migration to the new API",
      "Please plan this feature",
      "/plan add dark mode",
      "can you plan the refactor?",
      "let's plan the release",
      "I need a plan for the database change",
      "we want a proper step-by-step plan",
      "come up with a plan to speed up the build",
    ]) expect(wantsPlan(t), t).toBe(true);
  });

  it("leaves other requests alone, including ones that only mention a plan", () => {
    for (const t of [
      "",
      "fix the formatBytes bug",
      "explain the plan in the README",
      "what's the plan for tomorrow?",
      "implement the plan",
      "update the plan file with the new step",
      "write plan.md with the roadmap",
      "The plan is approved: .harness/plans/01-fix.md. Read the plan file first (I may have edited it), then carry it out.",
      "my plans changed, please add a footer",
      "explain how the planner picks a step",
    ]) expect(wantsPlan(t), t).toBe(false);
  });
});
