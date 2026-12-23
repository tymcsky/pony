import { MonitorSmartphone, QrCode, X } from "lucide-react";
import { useEffect, useState } from "react";
import { VERSION } from "../platform";
import { attempt, call, closeSettings, type Detail, type Theme, toast, useStore } from "../store";
import { IconButton } from "./parts";
import { Confirm, Row, Section, Select, Toggle } from "./settings/fields";

/** What the app on a phone shows until it knows a computer. */
export function PairPage() {
  const error = useStore((state) => state.connectionError);
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const pair = async (link: string) => {
    setBusy(true);
    const state = await attempt(() => call("app/pair", { link }));
    setBusy(false);
    if (!state) return;
    useStore.setState({ computer: state.computer ?? null, connectionError: null });
    toast(`Paired with ${state.computer}.`);
    void call("app/allow_notifications", {}).catch(() => {});
  };
  const scan = async () => {
    const link = await attempt(() => call("app/scan", {}));
    if (link) await pair(link);
  };
  return (
    <main className="pair">
      <img src="/icon.svg" alt="" width={64} height={64} />
      <h1>Connect to your computer</h1>
      {error && <p className="wrong">{error}</p>}
      <ol>
        <li>Open Pony on your computer.</li>
        <li>
          Go to <strong>Settings</strong>, then <strong>Phone</strong>, and choose <strong>Pair a phone</strong>.
        </li>
        <li>Scan the code that it shows.</li>
      </ol>
      <button type="button" className="primary" disabled={busy} onClick={() => void scan()}>
        <QrCode size={18} /> {busy ? "Connecting…" : "Scan the code"}
      </button>
      <details>
        <summary>Paste a link instead</summary>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void pair(link);
          }}
        >
          <input aria-label="Link" placeholder="pony://pair/…" autoCapitalize="none" autoCorrect="off" spellCheck={false} value={link} onChange={(event) => setLink(event.target.value)} />
          <button type="submit" disabled={busy || !link.trim()}>
            Connect
          </button>
        </form>
      </details>
    </main>
  );
}

/** The settings of the app itself. Those of Pony are only on the computer. */
export function PhoneSettings() {
  const { theme, detail, computer, connection } = useStore();
  const [background, setBackground] = useState<boolean>();
  const put = useStore.setState;
  const look = () => call("app/background", {}).then(setBackground, () => {});
  useEffect(() => {
    void look();
    // The user comes back from the settings of the phone.
    document.addEventListener("visibilitychange", look);
    window.addEventListener("focus", look);
    return () => {
      document.removeEventListener("visibilitychange", look);
      window.removeEventListener("focus", look);
    };
  }, []);
  const unpair = async () => {
    const state = await attempt(() => call("app/unpair", {}));
    if (state) put({ computer: null, sessions: {}, views: {}, active: null, settingsPage: null, folder: null, connectionError: null });
  };
  return (
    <div className="settings">
      <div className="settings-page">
        <header>
          <h2>Settings</h2>
          <IconButton label="Close the settings" onClick={closeSettings}>
            <X size={20} />
          </IconButton>
        </header>
        <Section title="Computer">
          <div className="card">
            <MonitorSmartphone size={20} />
            <div className="card-text">
              <strong>{computer}</strong>
              <p>{connection === "ready" ? "Connected" : "Not connected"}</p>
              <div className="card-buttons">
                <Confirm question="You need a new code to pair it again." yes="Disconnect" onConfirm={() => void unpair()}>
                  Disconnect this phone
                </Confirm>
              </div>
            </div>
          </div>
        </Section>
        <Section title="Notifications" hint="You hear about work that goes on when you leave the app. What starts on your computer later shows up within about 15 minutes.">
          <Row label="Sounds and kinds">
            {(id) => (
              <button type="button" id={id} onClick={() => void attempt(() => call("app/notification_settings", {}))}>
                Open
              </button>
            )}
          </Row>
          {background !== undefined && (
            <Row label="Run without battery limits" hint="Android may delay notifications otherwise.">
              {(id) => <Toggle id={id} value={background} onChange={() => void attempt(() => call("app/allow_background", {}))} />}
            </Row>
          )}
        </Section>
        <Section title="This app">
          <Row label="Theme">
            {(id) => (
              <Select id={id} value={theme} onChange={(theme) => put({ theme: theme as Theme })} options={[["system", "Like the system"], ["light", "Light"], ["dark", "Dark"]]} />
            )}
          </Row>
          <Row label="Show in the chat">
            {(id) => (
              <Select
                id={id}
                value={detail}
                onChange={(detail) => put({ detail: detail as Detail })}
                options={[["normal", "Tool calls in one line"], ["thinking", "Also the thinking"], ["verbose", "Every call with its output"]]}
              />
            )}
          </Row>
          <Row label="Version">{(id) => <output id={id}>{VERSION}</output>}</Row>
        </Section>
      </div>
    </div>
  );
}
