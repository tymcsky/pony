import { useEffect, useState } from "react";
import type { AwakeStatus } from "../../api";
import { attempt, call } from "../../store";
import { Row, Section, Toggle } from "./fields";

/** The switch that keeps this computer from falling asleep while the app is open. */
export function KeepAwake() {
  const [status, setStatus] = useState<AwakeStatus>();
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    void attempt(() => call("awake/status", {})).then((now) => now && setStatus(now));
  }, []);
  const enable = async (enabled: boolean) => {
    setBusy(true);
    const next = await attempt(() => call("awake/enable", { enabled }));
    if (next) setStatus(next);
    setBusy(false);
  };
  return (
    <Section title="Sleep" hint="Your phone cannot reach a computer that sleeps, and scheduled tasks wait until it is awake.">
      <Row label="Keep this computer awake" hint="While this app is open, also minimized, the computer does not fall asleep by itself. The screen can still turn off.">
        {(id) => <Toggle id={id} value={!!status?.enabled} onChange={(value) => !busy && void enable(value)} />}
      </Row>
      {status?.problem && <p className="result bad">{status.problem}</p>}
    </Section>
  );
}
