import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill } from "../format";
import { discardSpilled, noticeAction, retryWithFallback } from "../ipc/commands";
import type { FailedBatchView } from "../ipc/types";
import { useCommand, useModal } from "../notices/NoticeHost";

/**
 * "Batch N couldn't be summarised" above the feed. Retry sends the waiting
 * frames again, "Use fallback model" (only when one is configured) tries the
 * first fallback model, and Discard asks before dropping the frames.
 * `onDone` runs after each action so the feed reloads.
 */
export function FailedBatchNotice({
  batch,
  fallbackModels,
  onDone,
}: {
  batch: FailedBatchView;
  fallbackModels: string[];
  onDone: () => void;
}) {
  const command = useCommand();
  const modal = useModal();
  const f = copy.feed.failed;
  const run = async (p: Promise<unknown>) => {
    await command(p).catch(() => undefined);
    onDone();
  };
  const discard = async () => {
    const yes = await modal.confirm({
      title: fill(f.confirm.title, { n: batch.frames }),
      body: f.confirm.body,
      confirmLabel: f.confirm.confirm,
      cancelLabel: f.confirm.cancel,
      tone: "coral",
    });
    if (yes) await run(discardSpilled());
  };
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-surface border border-coral bg-coral-surface px-4 py-3 text-sm text-coral-ink">
      <span className="min-w-0 flex-1">{fill(f.title, { ordinal: batch.ordinal })}</span>
      <PillButton variant="secondary" onClick={() => void run(noticeAction("frames_waiting"))}>
        {f.retry}
      </PillButton>
      {fallbackModels.length > 0 && (
        <PillButton variant="secondary" onClick={() => void run(retryWithFallback())}>
          {f.useFallback}
        </PillButton>
      )}
      <PillButton variant="quiet" onClick={() => void discard()}>
        {f.discard}
      </PillButton>
    </div>
  );
}
