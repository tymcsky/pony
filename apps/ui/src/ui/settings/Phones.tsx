import { Smartphone } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { PhoneLink, PhoneStatus } from "../../api";
import { attempt, call, copy, startWithComputer } from "../../store";
import { age } from "../parts";
import { KeepAwake } from "./KeepAwake";
import { Confirm, Row, Section, Toggle } from "./fields";

/** Which phones can use Pony on this computer. */
export function PhonesPage() {
  const [status, setStatus] = useState<PhoneStatus>();
  const [link, setLink] = useState<{ made: PhoneLink; before: string[] }>();
  const [busy, setBusy] = useState(false);
  const look = useCallback(() => call("phones/status", {}).then(setStatus, () => {}), []);
  useEffect(() => {
    void look();
    const timer = setInterval(look, 2000);
    return () => clearInterval(timer);
  }, [look]);
  const phones = status?.phones ?? [];
  const added = link && phones.find(({ id }) => !link.before.includes(id));
  const enable = async (enabled: boolean) => {
    setBusy(true);
    setLink(undefined);
    const next = await attempt(() => call("phones/enable", { enabled }));
    if (next) setStatus(next);
    // Without this, a phone finds nobody after the computer was started again.
    await startWithComputer();
    setBusy(false);
  };
  const pair = async () => {
    setBusy(true);
    const before = phones.map(({ id }) => id);
    const made = await attempt(() => call("phones/pair", {}));
    if (made) setLink({ made, before });
    setBusy(false);
  };
  return (
    <>
      <Section title="Use Pony from your phone" hint="Start and follow sessions, and answer Pony's questions, also when you are not at home. You need Pony's app for Android.">
        <Row
          label="Let paired phones connect"
          hint={
            !status?.enabled
              ? "Pony then starts with this computer, and stays in the background. The computer has to be on and awake."
              : status.reachable
                ? "Phones can connect, also from other networks."
                : "Looking for a way to be reached from other networks."
          }
        >
          {(id) => <Toggle id={id} value={!!status?.enabled} onChange={(value) => !busy && void enable(value)} />}
        </Row>
        {status?.problem && <p className="result bad">{status.problem}</p>}
        {status?.enabled && !link && (
          <div className="form-buttons">
            <button type="button" className="primary" disabled={busy} onClick={() => void pair()}>
              <Smartphone size={15} /> {busy ? "One moment…" : "Pair a phone"}
            </button>
          </div>
        )}
        {status?.enabled && link && (added ? <p className="setting-note">{added.name} is paired.</p> : <Code link={link.made} onNew={() => void pair()} />)}
      </Section>
      <KeepAwake />
      {phones.length > 0 && (
        <Section title="Paired phones" hint="A phone can do in your sessions what you can do here. It cannot change these settings. Remove a phone that you lost.">
          <ul className="cards">
            {phones.map(({ id, name, connected, seen_ms }) => (
              <li key={id} className="card">
                <div className="card-text">
                  <strong>{name}</strong>
                  <p>{connected ? "Connected" : `Last connected ${seen(seen_ms)}`}</p>
                </div>
                <Confirm question="It can no longer connect." yes="Remove" onConfirm={() => void attempt(async () => setStatus(await call("phones/remove", { id })))}>
                  Remove
                </Confirm>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </>
  );
}

function seen(ms: number): string {
  const past = age(ms);
  return past === "now" ? "just now" : `${past} ago`;
}

function Code({ link, onNew }: { link: PhoneLink; onNew: () => void }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const left = Math.max(0, Math.ceil((link.expires_ms - now) / 1000));
  if (left === 0)
    return (
      <div className="setting-note">
        This code is too old now.
        <button type="button" onClick={onNew}>
          Make a new one
        </button>
      </div>
    );
  const size = link.code.length;
  const squares = link.code.flatMap((row, y) => [...row].flatMap((dark, x) => (dark === "1" ? [`M${x} ${y}h1v1h-1z`] : [])));
  return (
    <div className="pair-code">
      <svg viewBox={`-4 -4 ${size + 8} ${size + 8}`} role="img" aria-label="Code for pairing" shapeRendering="crispEdges">
        <rect x={-4} y={-4} width={size + 8} height={size + 8} fill="#fff" />
        <path d={squares.join("")} fill="#000" />
      </svg>
      <div>
        <p>Open Pony on your phone and scan this code. It pairs one phone, so show it to nobody else.</p>
        <p>
          Works for {Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")} more.
        </p>
        <button type="button" onClick={() => void copy(link.link)}>
          Copy as a link
        </button>
      </div>
    </div>
  );
}
