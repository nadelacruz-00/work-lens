import { useEffect, useId, useRef } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";

/**
 * Shown when Rust couldn't reach the clipboard (a Wayland session without a
 * clipboard manager): the plain text, read-only and pre-selected, with
 * [Mark as sent]. Inline, since the modal is kept for data-safety choices.
 */
export function ClipboardFallback({
  text,
  onMarkSent,
  disabled,
}: {
  text: string;
  onMarkSent: () => void;
  disabled: boolean;
}) {
  const f = copy.studio.fallback;
  const titleId = useId();
  const area = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    area.current?.focus();
    area.current?.select();
  }, [text]);
  return (
    <div role="group" aria-labelledby={titleId} className="flex flex-col gap-2 rounded-input border border-marigold bg-marigold-surface p-3">
      <p id={titleId} className="text-sm font-semibold text-text">
        {f.title}
      </p>
      <textarea
        ref={area}
        readOnly
        value={text}
        aria-label={f.textLabel}
        rows={8}
        className="wl-focus w-full resize-y rounded-input border border-muted bg-surface p-2 font-mono text-sm text-text"
      />
      <div>
        <PillButton variant="secondary" disabled={disabled} onClick={onMarkSent}>
          {copy.studio.exportBar.markSent}
        </PillButton>
      </div>
    </div>
  );
}
