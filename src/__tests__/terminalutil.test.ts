import { describe, expect, it } from "vitest";
import { appendOut, cleanOutput, npmScripts, promptFor, quoteArg, runCommand } from "../terminalUtil";

describe("terminal output", () => {
  it("drops colour codes and carriage returns", () => {
    expect(cleanOutput("\u001b[31mred\u001b[0m ok\r\nnext\r")).toBe("red ok\nnext");
    expect(cleanOutput("a\u001b]0;title\u0007b")).toBe("ab");
  });

  it("keeps the end of a long output, starting at a line", () => {
    const out = appendOut("", "line1\nline2\nline3\n", 12);
    expect(out.startsWith("…earlier output cut…\n")).toBe(true);
    expect(out.endsWith("line3\n")).toBe(true);
    expect(out).not.toContain("line1");
    expect(appendOut("a", "b")).toBe("ab");
  });

  it("shows PowerShell's prompt, or the folder name for other shells", () => {
    expect(promptFor("PowerShell", "C:\\work")).toBe("PS C:\\work> ");
    expect(promptFor("bash", "/home/me/proj")).toBe("proj $ ");
    expect(promptFor("bash", "/")).toBe("/ $ ");
  });
});

describe("running a file", () => {
  it("quotes a path for the shell", () => {
    expect(quoteArg("C:\\My Files\\a'b.py", true)).toBe("'C:\\My Files\\a''b.py'");
    expect(quoteArg("/tmp/a'b.py", false)).toBe("'/tmp/a'\\''b.py'");
  });

  it("picks the runner from the extension", () => {
    expect(runCommand("C:\\x y\\a.py", true)).toBe("python 'C:\\x y\\a.py'");
    expect(runCommand("/p/a.JS", false)).toBe("node '/p/a.JS'");
    expect(runCommand("C:\\s\\run.ps1", true)).toBe("& 'C:\\s\\run.ps1'");
    expect(runCommand("C:\\s\\run.bat", true)).toBe("& 'C:\\s\\run.bat'");
    expect(runCommand("/p/run.bat", false)).toBeNull();
    expect(runCommand("/p/readme.txt", false)).toBeNull();
    expect(runCommand("/p/noext", false)).toBeNull();
  });

  it("reads the scripts of a package.json", () => {
    expect(npmScripts('{"scripts":{"dev":"vite","build":"tsc","bad":1}}')).toEqual(["dev", "build"]);
    expect(npmScripts('{"name":"x"}')).toEqual([]);
    expect(npmScripts("not json")).toEqual([]);
  });
});
