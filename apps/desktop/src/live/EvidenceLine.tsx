import { useEffect, useRef, useState } from "react";
import { copy } from "../copy";
import { fill, hhmm } from "../format";
import { getEvidence } from "../ipc/commands";
import type { EvidenceView } from "../ipc/types";
import { useSessionView } from "../state/session";

const REFRESH_MS = 5000;

/** The words for one evidence; empty for nothing (no line). */
export function evidenceText(e: EvidenceView): string {
  const c = copy.evidence;
  switch (e.kind) {
    case "captured": {
      const base = e.app
        ? fill(c.captured, { time: hhmm(e.atMs), app: e.app })
        : fill(c.capturedNoApp, { time: hhmm(e.atMs) });
      return e.profile ? base + fill(c.profile, { profile: e.profile }) : base;
    }
    case "hidden":
      return c.hidden[e.reason];
    case "waiting":
      return c.waiting;
    case "away":
      return fill(c.away, { time: hhmm(e.sinceMs) });
    case "paused":
      return c.paused[e.reason];
    default:
      return "";
  }
}

/**
 * The header's one-line evidence of capture ("Last capture 10:05 · Firefox"),
 * shown only while recording or paused and refreshed every 5 s. Rust answers
 * `paused` whenever capture is paused. The text is a React text node.
 */
export function EvidenceLine() {
  const session = useSessionView();
  const active = session?.phase === "recording" || session?.phase === "paused";
  const rev = session?.rev;
  const [evidence, setEvidence] = useState<EvidenceView | null>(null);
  const latest = useRef(0);

  useEffect(() => {
    if (!active) {
      latest.current += 1;
      setEvidence(null);
      return;
    }
    let live = true;
    const load = () => {
      const id = ++latest.current;
      getEvidence()
        .then((e) => {
          if (live && id === latest.current) setEvidence(e);
        })
        .catch(() => undefined);
    };
    load();
    const timer = setInterval(load, REFRESH_MS);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [active, rev]);

  if (!active) return null;
  return <span aria-live="polite">{evidence ? evidenceText(evidence) : ""}</span>;
}
