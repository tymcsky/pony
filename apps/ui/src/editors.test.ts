import { expect, test } from "vitest";
import { firstChange } from "./diff";
import { chosenEditor } from "./editors";

const editors = [
  { id: "vscode", name: "VS Code" },
  { id: "notepad", name: "Notepad" },
];

test("the first editor is used until the user chooses one", () => {
  expect(chosenEditor({ editor: null, editors })?.id).toBe("vscode");
  expect(chosenEditor({ editor: "notepad", editors })?.id).toBe("notepad");
  // It is not installed any more.
  expect(chosenEditor({ editor: "zed", editors })?.id).toBe("vscode");
  expect(chosenEditor({ editor: null, editors: [] })).toBeUndefined();
});

test("any program can be the editor", () => {
  const editor = "C:\\Tools\\My Editor.exe";
  expect(chosenEditor({ editor, editors })).toEqual({ id: editor, name: "My Editor" });
});

test("a change opens where it starts", () => {
  expect(firstChange("@@ -4,3 +4,4 @@\n a\n b\n+c\n d\n")).toBe(6);
  expect(firstChange("@@ -4,3 +4,2 @@\n a\n-b\n c\n")).toBe(5);
  expect(firstChange("")).toBeUndefined();
});
