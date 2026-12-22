import { Check, X } from "lucide-react";
import {
  type ButtonHTMLAttributes,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useEffect,
  useRef,
  useState,
} from "react";

export function IconButton({
  label,
  keys,
  active,
  children,
  className = "",
  ...rest
}: { label: string; keys?: string; active?: boolean } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      className={`icon ${active ? "active" : ""} ${className}`}
      aria-label={label}
      aria-pressed={active}
      title={keys ? `${label} (${keys})` : label}
      {...rest}
    >
      {children}
    </button>
  );
}

export interface Choice {
  label: string;
  hint?: string;
  icon?: ReactNode;
  checked?: boolean;
  danger?: boolean;
  disabled?: boolean;
  onPick: () => void;
}
export type MenuItem = Choice | { heading: string } | "line";

/** A button that opens a list. Arrow keys move in it, and Escape closes it. */
export function Menu({
  button,
  items,
  label,
  up,
  end,
  className = "",
  id,
}: {
  button: ReactNode;
  items: MenuItem[];
  label: string;
  /** Opens above the button. */
  up?: boolean;
  /** Lines up with the right end of the button. */
  end?: boolean;
  className?: string;
  /** Lets a keyboard shortcut open it. */
  id?: string;
}) {
  const [open, setOpen] = useState(false);
  const place = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const list = place.current?.querySelector<HTMLElement>(".menu");
    (list?.querySelector<HTMLElement>('[aria-checked="true"]') ?? list?.querySelector<HTMLElement>("button"))?.focus();
    const outside = (event: globalThis.PointerEvent) => {
      if (!place.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside, true);
    return () => document.removeEventListener("pointerdown", outside, true);
  }, [open]);
  const close = () => {
    setOpen(false);
    place.current?.querySelector<HTMLElement>(".menu-button")?.focus();
  };
  return (
    <div
      className="menu-place"
      ref={place}
      onKeyDown={(event) => {
        if (!open) return;
        if (event.key === "Escape") {
          event.stopPropagation();
          close();
        }
        const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
        if (!step) return;
        event.preventDefault();
        const choices = [...place.current!.querySelectorAll<HTMLElement>(".menu button:enabled")];
        const at = choices.indexOf(document.activeElement as HTMLElement);
        choices[(at + step + choices.length) % choices.length]?.focus();
      }}
    >
      <button
        type="button"
        id={id}
        className={`menu-button ${className}`}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {button}
      </button>
      {open && (
        <div className={`menu ${up ? "up" : ""} ${end ? "end" : ""}`} role="menu" aria-label={label}>
          {items.map((item, index) => {
            if (item === "line") return <hr key={index} />;
            if ("heading" in item)
              return (
                <div className="menu-heading" key={index}>
                  {item.heading}
                </div>
              );
            return (
              <button
                type="button"
                key={index}
                role={item.checked === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={item.checked}
                disabled={item.disabled}
                className={item.danger ? "danger" : ""}
                onClick={() => {
                  close();
                  item.onPick();
                }}
              >
                {item.icon}
                <span className="menu-label">
                  {item.label}
                  {item.hint && <small>{item.hint}</small>}
                </span>
                {item.checked && <Check size={15} />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** A line between two areas that can be dragged. */
export function Divider({
  value,
  min,
  max,
  side,
  onChange,
  label,
}: {
  value: number;
  min: number;
  max: number;
  /** Which side of the line has the width `value`. */
  side: "left" | "right";
  onChange: (value: number) => void;
  label: string;
}) {
  const limit = (next: number) => Math.round(Math.min(Math.max(next, min), max));
  const down = (event: ReactPointerEvent<HTMLDivElement>) => {
    const line = event.currentTarget;
    const from = event.clientX;
    line.setPointerCapture(event.pointerId);
    document.body.classList.add("dragging");
    const move = (next: globalThis.PointerEvent) => {
      const moved = next.clientX - from;
      onChange(limit(value + (side === "left" ? moved : -moved)));
    };
    const up = () => {
      line.removeEventListener("pointermove", move);
      document.body.classList.remove("dragging");
    };
    line.addEventListener("pointermove", move);
    line.addEventListener("lostpointercapture", up, { once: true });
  };
  return (
    <div
      className="divider"
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={value}
      tabIndex={0}
      onPointerDown={down}
      onKeyDown={(event) => {
        const step = { ArrowLeft: -24, ArrowRight: 24 }[event.key];
        if (step) onChange(limit(value + (side === "left" ? step : -step)));
      }}
    />
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <strong>{title}</strong>
      {children && <p>{children}</p>}
    </div>
  );
}

export function PaneHeader({ children, onClose }: { children: ReactNode; onClose: () => void }) {
  return (
    <header className="pane-header">
      {children}
      <IconButton label="Close" keys="Ctrl+\" onClick={onClose}>
        <X size={16} />
      </IconButton>
    </header>
  );
}

export function Meter({ share }: { share: number }) {
  const shown = Math.min(Math.max(share, 0), 1);
  const style = { "--share": `${shown * 360}deg` } as CSSProperties;
  return <span className={`meter ${shown > 0.75 ? "full" : ""}`} style={style} />;
}

export function shortNumber(value: number): string {
  if (value < 1000) return String(value);
  if (value < 1_000_000) return `${(value / 1000).toFixed(value < 10_000 ? 1 : 0)}K`;
  return `${(value / 1_000_000).toFixed(1)}M`;
}

export function age(ms: number, now = Date.now()): string {
  const minutes = Math.floor((now - ms) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h`;
  return `${Math.floor(minutes / 1440)}d`;
}

export function duration(seconds: number): string {
  if (seconds < 60) return `${Math.max(Math.round(seconds), 0)}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${Math.round(seconds % 60)}s`;
  return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
}

export function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}
