import { useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { dayMonthTime, dayString, fill } from "../format";
import { pickZipPath } from "../ipc/bridge";
import { exportDiagnostics, getDiagnostics } from "../ipc/commands";
import type { CommandError, ComponentsView, CountersSnapshot, DiagnosticsView } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

const d = copy.settings.diagnostics;

/** Re-read while the section is open, so the counters stay live. */
const REFRESH_MS = 5000;

// Every counter needs a label: a new core counter fails to compile here.
const LABELS: Record<keyof CountersSnapshot, string> = d.counters;
const COUNTERS = Object.keys(LABELS) as (keyof CountersSnapshot)[];

function componentLines(c: ComponentsView): string[] {
  const iface = c.extensionInterface ?? "";
  return [
    fill(d.extension[c.extension], { interface: iface, found: c.extensionFound ?? "" }),
    fill(d.helper[c.helper], { browsers: c.helperBrowsers.join(", ") }),
    d.keystore[c.keystore],
    d.disk[c.disk],
    fill(d.schema, { schema: c.schema }),
  ];
}

function errorTime(ts: string): string {
  const ms = Date.parse(ts);
  return Number.isNaN(ms) ? ts : dayMonthTime(ms);
}

function Heading(props: { id: string; text: string }) {
  return (
    <h4 id={props.id} className="text-xs font-semibold uppercase tracking-wide text-muted">
      {props.text}
    </h4>
  );
}

/** Live counters, the last 20 errors, each component's status and the bundle export. */
export function Diagnostics() {
  const toast = useToast();
  const command = useCommand();
  const [view, setView] = useState<DiagnosticsView | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    const read = () =>
      getDiagnostics()
        .then((v) => {
          if (!active) return;
          setView(v);
          setLoadFailed(false);
        })
        .catch(() => active && setLoadFailed(true));
    void read();
    const timer = setInterval(() => void read(), REFRESH_MS);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [attempt]);

  const exportNow = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const path = await pickZipPath(fill(d.fileName, { day: dayString(new Date()) }), d.filter);
      if (!path) return;
      try {
        const done = await command(exportDiagnostics(path).then(() => true));
        if (done) toast.push(d.exported);
      } catch (err) {
        // A path core refuses (not absolute, not .zip) says why.
        const refused = err as Partial<CommandError> | null;
        if (typeof refused?.message === "string") toast.push(refused.message);
      }
    } finally {
      setBusy(false);
    }
  };

  if (!view) {
    return loadFailed ? (
      <div className="flex flex-wrap items-center gap-3 text-sm text-text">
        <span>{d.loadFailed}</span>
        <PillButton variant="quiet" className="h-8 px-3" onClick={() => setAttempt((n) => n + 1)}>
          {d.reload}
        </PillButton>
      </div>
    ) : (
      <p className="text-sm text-muted">{d.loading}</p>
    );
  }

  return (
    <div className="flex min-w-0 flex-col gap-4">
      <p className="text-sm text-muted">{fill(d.version, { version: view.appVersion })}</p>
      <section className="flex min-w-0 flex-col gap-2">
        <Heading id="diagnostics-components" text={d.componentsTitle} />
        <ul aria-labelledby="diagnostics-components" className="flex min-w-0 flex-col gap-1 text-sm text-text">
          {componentLines(view.components).map((line) => (
            <li key={line} className="min-w-0 break-words">
              {line}
            </li>
          ))}
        </ul>
      </section>
      <section className="flex min-w-0 flex-col gap-2">
        <Heading id="diagnostics-counters" text={d.countersTitle} />
        <ul aria-labelledby="diagnostics-counters" className="grid grid-cols-1 gap-x-6 gap-y-1 font-mono text-xs text-text sm:grid-cols-2">
          {COUNTERS.map((key) => (
            <li key={key} className="flex min-w-0 justify-between gap-3">
              <span className="truncate text-muted">{LABELS[key]}</span>
              <span>{view.counters[key]}</span>
            </li>
          ))}
        </ul>
      </section>
      <section className="flex min-w-0 flex-col gap-2">
        <Heading id="diagnostics-errors" text={d.errorsTitle} />
        {view.errors.length === 0 ? (
          <p className="text-sm text-muted">{d.noErrors}</p>
        ) : (
          <ul aria-labelledby="diagnostics-errors" className="flex min-w-0 flex-col gap-1 font-mono text-xs text-text">
            {view.errors.map((e, i) => (
              <li key={`${e.ts}-${i}`} className="min-w-0 break-words">
                {fill(d.errorRow, { code: e.code, time: errorTime(e.ts), message: e.message })}
              </li>
            ))}
          </ul>
        )}
      </section>
      <div>
        <PillButton variant="secondary" disabled={busy} onClick={() => void exportNow()}>
          {d.export}
        </PillButton>
      </div>
    </div>
  );
}
