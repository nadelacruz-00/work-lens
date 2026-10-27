import { useEffect, useId, useRef, useState } from "react";
import { CircularCheckbox } from "../components/primitives/CircularCheckbox";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill, hhmm } from "../format";
import { regenerate, resetYesterdayRef, setYesterdayRef } from "../ipc/commands";
import type { SessionSpan, YesterdayRefView } from "../ipc/types";
import { useInFlight } from "../live/useInFlight";
import { useCommand } from "../notices/NoticeHost";

const span = (s: SessionSpan) =>
  fill(copy.studio.regenerate.session, { start: hhmm(s.startedAtMs), end: s.endedAtMs === null ? "" : hhmm(s.endedAtMs) });

/**
 * Yesterday's Ref (saved as today's override on blur; "Reset to finalized"
 * while an override is in effect), Merge Day when today has more than one
 * session (all checked by default), and [Regenerate].
 */
export function RegeneratePanel({
  yesterdayRef,
  sessions,
  regenerating,
  unsaved,
  onChanged,
}: {
  yesterdayRef: YesterdayRefView | null;
  sessions: SessionSpan[];
  regenerating: boolean;
  /** Unsaved editor edits: the new draft would drop them, so Regenerate is off. */
  unsaved: boolean;
  onChanged: () => void;
}) {
  const r = copy.studio.regenerate;
  const command = useCommand();
  const { busy, run } = useInFlight(null);
  const refId = useId();
  const stored = yesterdayRef?.text ?? "";
  const [text, setText] = useState(stored);
  const editing = useRef(false);
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  useEffect(() => {
    if (!editing.current) setText(stored);
  }, [stored]);

  const ids = sessions.map((s) => s.id).join(",");
  const [unchecked, setUnchecked] = useState<Set<number>>(new Set());
  useEffect(() => setUnchecked(new Set()), [ids]);
  const merge = sessions.length > 1;
  const checked = sessions.filter((s) => !unchecked.has(s.id)).map((s) => s.id);

  const saveRef = () => {
    editing.current = false;
    if (text === stored) return;
    const p = command(setYesterdayRef(text)).then(onChanged);
    saving.current = p;
  };

  const reset = () => {
    void command(resetYesterdayRef()).then(() => {
      editing.current = false;
      onChanged();
    });
  };

  const go = () => {
    const chosen = merge && checked.length < sessions.length ? checked : null;
    void run(async () => {
      await saving.current;
      await regenerate(chosen);
    }).then(onChanged);
  };

  return (
    <section aria-label={r.label} className="flex flex-col gap-3 border-t border-hairline pt-4">
      <div className="flex flex-col gap-1">
        <div className="flex items-baseline justify-between gap-2">
          <label htmlFor={refId} className="text-sm font-semibold text-text">
            {r.yesterdayRef}
          </label>
          {yesterdayRef?.source === "override" && (
            <button type="button" onClick={reset} className="wl-focus text-sm text-accent-ink underline-offset-2 hover:underline">
              {r.reset}
            </button>
          )}
        </div>
        <textarea
          id={refId}
          value={text}
          rows={3}
          onFocus={() => {
            editing.current = true;
          }}
          onChange={(e) => {
            editing.current = true;
            setText(e.target.value);
          }}
          onBlur={saveRef}
          className="wl-focus w-full resize-y rounded-input border border-muted bg-surface p-2 text-sm text-text"
        />
      </div>
      {merge && (
        <fieldset className="flex flex-col gap-2">
          <legend className="text-sm font-semibold text-text">{r.mergeDay}</legend>
          {sessions.map((s) => {
            const label = span(s);
            return (
              <div key={s.id} className="flex items-center gap-2">
                <CircularCheckbox
                  label={label}
                  checked={!unchecked.has(s.id)}
                  onChange={(on) =>
                    setUnchecked((cur) => {
                      const nextSet = new Set(cur);
                      if (on) nextSet.delete(s.id);
                      else nextSet.add(s.id);
                      return nextSet;
                    })
                  }
                />
                <span aria-hidden="true" className="font-mono text-sm text-text">
                  {label}
                </span>
              </div>
            );
          })}
        </fieldset>
      )}
      <div>
        <PillButton variant="secondary" disabled={regenerating || unsaved || busy || (merge && checked.length === 0)} onClick={go}>
          {r.button}
        </PillButton>
      </div>
    </section>
  );
}
