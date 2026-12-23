import type { Editor } from "./api";

/** The editor that files open in: the one the user chose, or else the first one that was found. */
export function chosenEditor({ editor, editors }: { editor: string | null; editors: Editor[] }): Editor | undefined {
  // Any other program is known by its path.
  if (editor && /[\\/]/.test(editor)) {
    const file = editor.split(/[\\/]/).at(-1)!;
    return { id: editor, name: file.replace(/\.exe$/i, "") };
  }
  return editors.find(({ id }) => id === editor) ?? editors[0];
}
