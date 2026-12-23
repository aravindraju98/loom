import { describe, expect, it } from "vitest";
import { applySkill, matchSkills, skillIn, slashAt, withoutCommand } from "../skillCommand";

describe("/ to use a skill", () => {
  it("opens only for a /word at the start of the message", () => {
    expect(slashAt("/", 1)).toEqual({ start: 0, query: "" });
    expect(slashAt("/front", 6)).toEqual({ start: 0, query: "front" });
    expect(slashAt("/frontend-design build", 22)).toBeNull();
    expect(slashAt("use /front", 10)).toBeNull();
    expect(slashAt("/usr/bin", 8)).toBeNull();
  });

  it("puts the skill's name in place of the /word, keeping the rest", () => {
    expect(applySkill("/fr", slashAt("/fr", 3)!, "frontend-design")).toEqual({ text: "/frontend-design ", caret: 17 });
    expect(applySkill("/front a page", slashAt("/front a page", 3)!, "frontend-design")).toEqual({ text: "/frontend-design a page", caret: 17 });
  });

  it("finds the skill a message starts with", () => {
    const names = ["front", "frontend-design", "my skill"];
    expect(skillIn("/frontend-design a page", names)).toBe("frontend-design");
    expect(skillIn("/Front\na page", names)).toBe("front");
    expect(skillIn("/my skill now", names)).toBe("my skill");
    expect(skillIn("/frontend", names)).toBeNull();
    expect(skillIn("use /front", names)).toBeNull();
  });

  it("leaves the command out when guessing what is asked", () => {
    expect(withoutCommand("/plan-trip to Rome")).toBe("to Rome");
    expect(withoutCommand("/usr/bin is full")).toBe("/usr/bin is full");
    expect(withoutCommand("build it")).toBe("build it");
  });

  it("lists enabled skills, names that start with the typed part first", () => {
    const s = (name: string, enabled = true) => ({ name, enabled });
    expect(matchSkills([s("web-design"), s("design"), s("design-off", false), s("notes")], "des").map((x) => x.name)).toEqual(["design", "web-design"]);
  });
});
