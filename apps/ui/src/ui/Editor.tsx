import { ChevronDown, SquarePen } from "lucide-react";
import { useEffect } from "react";
import { firstChange } from "../diff";
import { chosenEditor } from "../editors";
import { isPhone } from "../platform";
import { loadEditors, openInEditor, pickEditor, useStore } from "../store";
import { IconButton, Menu } from "./parts";
import { Select } from "./settings/fields";

function useEditor() {
  const editor = useStore((state) => state.editor);
  const editors = useStore((state) => state.editors);
  return { chosen: chosenEditor({ editor, editors }), editors };
}

/** Opens a file in the editor of the user, with a list of the other ones. */
export function EditorButton({ path, line }: { path: string; line?: number }) {
  const { chosen, editors } = useEditor();
  return (
    <div className="editor-button">
      <button type="button" title={`Open in ${chosen?.name ?? "your editor"}`} onClick={() => void openInEditor(path, line)}>
        <SquarePen size={14} /> {chosen?.name ?? "Open in your editor"}
      </button>
      <Menu
        end
        label="Choose the editor"
        className="icon"
        button={<ChevronDown size={14} />}
        items={[
          ...editors.map(({ id, name }) => ({
            label: name,
            checked: id === chosen?.id,
            onPick: () => {
              useStore.setState({ editor: id });
              void openInEditor(path, line, id);
            },
          })),
          { label: "Another program…", onPick: () => void pickEditor((editor) => openInEditor(path, line, editor)) },
        ]}
      />
    </div>
  );
}

export function EditorIcon({ path, patch }: { path: string; patch?: string | null }) {
  const { chosen } = useEditor();
  if (isPhone) return null;
  return (
    <IconButton label={`Open in ${chosen?.name ?? "your editor"}`} onClick={() => void openInEditor(path, patch ? firstChange(patch) : undefined)}>
      <SquarePen size={14} />
    </IconButton>
  );
}

const OTHER = "\0other";
export function EditorSelect({ id }: { id: string }) {
  const { chosen, editors } = useEditor();
  // One may have been installed since Pony started.
  useEffect(() => void loadEditors(), []);
  const own = chosen && !editors.some((one) => one.id === chosen.id) ? [chosen] : [];
  const options = [...editors, ...own].map(({ id, name }): [string, string] => [id, name]);
  if (!chosen) options.unshift(["", "None found"]);
  return (
    <Select
      id={id}
      value={chosen?.id ?? ""}
      options={[...options, [OTHER, "Another program…"]]}
      onChange={(next) => (next === OTHER ? void pickEditor() : useStore.setState({ editor: next || null }))}
    />
  );
}
