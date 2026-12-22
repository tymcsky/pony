import { useEffect, useState } from "react";
import { useSettings, writeSettings } from "../../settingsStore";

/** Everything as text, for what has no field, and to repair a mistake. */
export function FilePage() {
  const info = useSettings((state) => state.info)!;
  const [text, setText] = useState(info.text);
  const [version, setVersion] = useState(info.version);
  const isChanged = text.replace(/\r\n/g, "\n") !== info.text.replace(/\r\n/g, "\n");
  useEffect(() => {
    // What the user wrote is not lost when the file changes elsewhere.
    if (isChanged && version !== info.version) return;
    setText(info.text);
    setVersion(info.version);
  }, [info.text, info.version]);
  const save = async () => {
    const lines = info.text.includes("\r\n") ? text.replace(/\r?\n/g, "\r\n") : text;
    if (await writeSettings(version, lines)) setVersion(useSettings.getState().info!.version);
  };
  return (
    <div className="settings-file">
      <p className="section-hint">
        <code>{info.path}</code> has all of these settings. <code>pony config</code> changes them in a terminal, and <code>pony config keys</code> lists every one.
      </p>
      {info.problem && <p className="result bad">{info.problem}</p>}
      <textarea
        className="editor"
        aria-label="Settings file"
        spellCheck={false}
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if ((event.ctrlKey || event.metaKey) && event.code === "KeyS") {
            event.preventDefault();
            void save();
          }
        }}
      />
      <div className="form-buttons">
        <button type="button" className="primary" disabled={!isChanged} onClick={() => void save()}>
          Save
        </button>
        <button
          type="button"
          disabled={!isChanged}
          onClick={() => {
            setText(info.text);
            setVersion(info.version);
          }}
        >
          Take back
        </button>
      </div>
    </div>
  );
}
