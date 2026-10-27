import { useCallback, useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill } from "../format";
import { pickMarkdownPath } from "../ipc/bridge";
import { copyForEmail, exportMarkdown, markAsSent } from "../ipc/commands";
import type { CommandError, GroupKind, ViewKind } from "../ipc/types";
import { useShortcut } from "../layout/shortcuts";
import { useInFlight } from "../live/useInFlight";
import { useToast } from "../notices/NoticeHost";
import { ClipboardFallback } from "./ClipboardFallback";

/**
 * Copy for Email, Export Markdown and Mark as sent for the view on screen.
 * Each finalizes the draft and toasts what happened; Rust writes the
 * clipboard (the HTML never enters the DOM). Ctrl+Shift+C is Copy while it
 * is enabled.
 */
export function ExportBar({
  draftId,
  day,
  view,
  group,
  locked,
  unsaved,
  onFinalized,
}: {
  draftId: number;
  /** YYYY-MM-DD, for the file name. */
  day: string;
  view: ViewKind;
  group: GroupKind;
  /** Regenerating: every action is off. */
  locked: boolean;
  /** Unsaved edits: Copy and Export would send the saved draft, so they are off. */
  unsaved: boolean;
  onFinalized: () => void;
}) {
  const e = copy.studio.exportBar;
  const toast = useToast();
  const { busy, run } = useInFlight(null);
  const [fallback, setFallback] = useState<string | null>(null);
  const copyEnabled = !locked && !unsaved && !busy;
  // The fallback text belongs to one draft and view; Mark as sent must not land on another.
  useEffect(() => setFallback(null), [draftId, view, group]);

  const copyNow = useCallback(() => {
    void run(() => copyForEmail(draftId, view, group)).then((r) => {
      if (!r) return;
      if (r.copied) {
        setFallback(null);
        toast.push(copy.studio.toasts.copied);
        onFinalized();
      } else {
        setFallback(r.text ?? "");
      }
    });
  }, [run, draftId, view, group, toast, onFinalized]);

  useShortcut("copyForEmail", copyEnabled ? copyNow : null);

  const exportNow = () => {
    void run(async () => {
      const path = await pickMarkdownPath(fill(e.fileName, { day }), e.filter);
      if (!path) return false;
      try {
        await exportMarkdown(draftId, view, group, path);
      } catch (err) {
        // A path core refuses (not absolute, not .md) says why; anything else toasts its code.
        const refused = err as Partial<CommandError> | null;
        if (refused?.code !== "validation" || typeof refused.message !== "string") throw err;
        toast.push(refused.message);
        return false;
      }
      return true;
    }).then((done) => {
      if (!done) return;
      toast.push(copy.studio.toasts.exported);
      onFinalized();
    });
  };

  const markNow = () => {
    void run(() => markAsSent(draftId).then(() => true)).then((done) => {
      if (!done) return;
      setFallback(null);
      toast.push(copy.studio.toasts.marked);
      onFinalized();
    });
  };

  return (
    <div className="flex flex-col gap-3">
      <div role="group" aria-label={e.label} className="flex flex-wrap gap-2">
        <PillButton variant="primary" disabled={!copyEnabled} onClick={copyNow}>
          {e.copy}
        </PillButton>
        <PillButton variant="secondary" disabled={locked || unsaved || busy} onClick={exportNow}>
          {e.export}
        </PillButton>
        <PillButton variant="quiet" disabled={locked || busy} onClick={markNow}>
          {e.markSent}
        </PillButton>
      </div>
      {fallback !== null && <ClipboardFallback text={fallback} disabled={locked || busy} onMarkSent={markNow} />}
    </div>
  );
}
