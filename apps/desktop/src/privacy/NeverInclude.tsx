import { useEffect, useId, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { setNeverInclude } from "../ipc/commands";
import type { CommandError } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

/** The "never include" instructions pass 1 and pass 2 send, one per line. */
export function NeverInclude({ lines }: { lines: string[] }) {
  const n = copy.privacy.neverInclude;
  const command = useCommand();
  const toast = useToast();
  const id = useId();
  const joined = lines.join("\n");
  const [text, setText] = useState(joined);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // A reload with other stored lines replaces the box.
  useEffect(() => setText(joined), [joined]);

  const save = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const saved = await command(setNeverInclude(text.split("\n")));
      if (saved) {
        setText(saved.join("\n"));
        toast.push(n.saved);
      }
    } catch (e) {
      setError((e as Partial<CommandError> | null)?.message ?? copy.commandErrors.validation);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <label htmlFor={`${id}-box`} className="text-sm font-semibold text-text">
        {n.label}
      </label>
      <textarea
        id={`${id}-box`}
        value={text}
        rows={5}
        onChange={(e) => {
          setText(e.target.value);
          setError(null);
        }}
        aria-invalid={error ? true : undefined}
        aria-describedby={[`${id}-help`, error ? `${id}-error` : null].filter(Boolean).join(" ")}
        className={`wl-focus min-h-24 rounded-input border bg-surface px-3 py-2 text-sm text-text ${
          error ? "border-coral" : "border-muted"
        }`}
      />
      <p id={`${id}-help`} className="text-sm text-muted">
        {n.help}
      </p>
      {error && (
        <p id={`${id}-error`} className="text-sm text-coral-ink">
          {error}
        </p>
      )}
      <PillButton variant="secondary" disabled={busy} className="self-start" onClick={() => void save()}>
        {n.save}
      </PillButton>
    </div>
  );
}
