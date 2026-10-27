import { useEffect, useRef, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { setSpendCap } from "../ipc/commands";
import type { CommandError } from "../ipc/types";
import { useToast } from "../notices/NoticeHost";

const c = copy.costs.cap;

/**
 * The monthly spending cap. `focusRequest` (the status bar's Raise cap lands
 * here) focuses the field once it is true.
 */
export function CapEditor({
  capUsd,
  focusRequest,
  onSaved,
}: {
  capUsd: number;
  focusRequest: boolean;
  onSaved: () => void;
}) {
  const toast = useToast();
  const input = useRef<HTMLInputElement>(null);
  const [text, setText] = useState(capUsd.toFixed(2));
  const [error, setError] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);

  useEffect(() => setText(capUsd.toFixed(2)), [capUsd]);
  useEffect(() => {
    if (!focusRequest) return;
    const el = input.current;
    el?.scrollIntoView?.({ block: "center" });
    el?.focus();
  }, [focusRequest]);

  const save = async () => {
    if (busy) return;
    const trimmed = text.trim().replace(/^\$/, "");
    const usd = /^\d+(\.\d{1,2})?$/.test(trimmed) ? Number(trimmed) : Number.NaN;
    if (!(usd > 0)) {
      setError(c.invalid);
      return;
    }
    setBusy(true);
    try {
      await setSpendCap(usd);
      setError(undefined);
      toast.push(c.saved);
      onSaved();
    } catch (e) {
      const err = e as Partial<CommandError> | null;
      if (err?.code === "validation") setError(err.message ?? c.invalid);
      else toast.push(copy.commandErrors[err?.code && Object.hasOwn(copy.commandErrors, err.code) ? err.code : "internal"]);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div id="costs-cap" className="flex min-w-0 scroll-mt-4 flex-col gap-3">
      <h2 className="font-serif text-xl font-semibold text-text">{c.title}</h2>
      <div className="flex flex-wrap items-end gap-3">
        <div className="flex items-end gap-2">
          <span className="pb-2 font-mono text-sm text-muted">$</span>
          <TextField
            ref={input}
            label={c.label}
            inputMode="decimal"
            className="w-32 font-mono"
            value={text}
            error={error}
            onChange={(v) => {
              setText(v);
              setError(undefined);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") void save();
            }}
          />
        </div>
        <PillButton variant="secondary" disabled={busy} onClick={() => void save()}>
          {c.save}
        </PillButton>
      </div>
      <p className="text-sm text-muted">{c.hint}</p>
    </div>
  );
}
