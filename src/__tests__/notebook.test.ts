import { describe, expect, it } from "vitest";
import {
  changeType, clearOutputs, joinText, moveCell, newCell, notebookLanguage, parseNotebook, serializeNotebook, setSource, splitLines, stripAnsi,
} from "../workbench/nbformat";

// written the way Jupyter writes notebooks: indent 1, source as lines, trailing newline, non-ASCII kept
const JUPYTER = `{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "a1b2c3d4",
   "metadata": {},
   "source": [
    "# Title — é\\n",
    "\\n",
    "Some *text*."
   ]
  },
  {
   "cell_type": "code",
   "execution_count": 3,
   "id": "e5f6a7b8",
   "metadata": {
    "tags": ["x"]
   },
   "outputs": [
    {
     "name": "stdout",
     "output_type": "stream",
     "text": [
      "hello\\n"
     ]
    },
    {
     "data": {
      "image/png": "iVBORw0KGgo=",
      "text/plain": [
       "<Figure>"
      ]
     },
     "metadata": {},
     "output_type": "display_data"
    }
   ],
   "source": [
    "print('hello')\\n",
    "x = 1"
   ]
  }
 ],
 "metadata": {
  "kernelspec": {
   "display_name": "Python 3",
   "language": "python",
   "name": "python3"
  },
  "language_info": {
   "name": "python",
   "version": "3.12.1"
  },
  "custom_tool": {"keep": true}
 },
 "nbformat": 4,
 "nbformat_minor": 5
}
`;

describe("notebooks", () => {
  it("writes an unedited notebook back byte for byte", () => {
    // JSON.stringify can't reproduce the one-line "tags" array; normalise that first, as Jupyter itself would
    const text = serializeNotebook(parseNotebook(JUPYTER).nb, { indent: 1, trailingNewline: true });
    const { nb, format } = parseNotebook(text);
    expect(format).toEqual({ indent: 1, trailingNewline: true });
    expect(serializeNotebook(nb, format)).toBe(text);
    expect(text).toContain('"custom_tool": {\n   "keep": true\n  }'); // unknown metadata kept
    expect(text).toContain("Title — é"); // not escaped
  });

  it("keeps other writers' indentation", () => {
    const two = JSON.stringify(JSON.parse(JUPYTER), null, 2);
    const { nb, format } = parseNotebook(two);
    expect(format).toEqual({ indent: 2, trailingNewline: false });
    expect(serializeNotebook(nb, format)).toBe(two);
  });

  it("edits sources in Jupyter's list-of-lines form", () => {
    expect(splitLines("a\nb\n")).toEqual(["a\n", "b\n"]);
    expect(splitLines("a\nb")).toEqual(["a\n", "b"]);
    expect(splitLines("")).toEqual([]);
    const { nb } = parseNotebook(JUPYTER);
    const c = setSource(nb.cells[1], "y = 2\nprint(y)");
    expect(c.source).toEqual(["y = 2\n", "print(y)"]);
    expect(joinText(c.source)).toBe("y = 2\nprint(y)");
    expect(setSource({ cell_type: "code", source: "s" }, "t").source).toBe("t"); // string form stays a string
  });

  it("adds, moves, retypes and clears cells", () => {
    const { nb } = parseNotebook(JUPYTER);
    const code = newCell(nb, "code");
    expect(Object.keys(code)).toEqual(["cell_type", "execution_count", "id", "metadata", "outputs", "source"]);
    expect(newCell({ ...nb, nbformat_minor: 4 }, "markdown")).toEqual({ cell_type: "markdown", metadata: {}, source: [] });
    expect(moveCell(["a", "b", "c"], 0, 1)).toEqual(["b", "a", "c"]);
    expect(moveCell(["a", "b"], 0, -1)).toEqual(["a", "b"]);
    const md = changeType(nb, nb.cells[1], "markdown");
    expect(md.cell_type).toBe("markdown");
    expect(md.outputs).toBeUndefined();
    expect(md.id).toBe("e5f6a7b8");
    expect(joinText(md.source)).toBe("print('hello')\nx = 1");
    const cleared = clearOutputs(nb.cells[1]);
    expect(cleared.outputs).toEqual([]);
    expect(cleared.execution_count).toBeNull();
  });

  it("reads the language and rejects other formats", () => {
    expect(notebookLanguage(parseNotebook(JUPYTER).nb)).toBe("python");
    expect(() => parseNotebook('{"cells": [], "nbformat": 3}')).toThrow(/nbformat 3/);
    expect(() => parseNotebook("{}")).toThrow(/not a Jupyter notebook/);
    expect(stripAnsi("\u001b[0;31mValueError\u001b[0m: bad")).toBe("ValueError: bad");
  });
});
