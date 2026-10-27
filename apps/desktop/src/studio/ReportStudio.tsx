import { useCallback, useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { Segmented } from "../components/primitives/Segmented";
import { copy } from "../copy";
import { fill, hhmm } from "../format";
import { cancelRegenerate, getStudio, regenerate, unmarkToday } from "../ipc/commands";
import type { GroupKind, StudioView, SummaryEvent, ViewKind } from "../ipc/types";
import { useInFlight } from "../live/useInFlight";
import { useCommand } from "../notices/NoticeHost";
import { DraftEditor } from "./DraftEditor";
import { DraftView } from "./DraftView";
import { ExportBar } from "./ExportBar";
import { PersonalView } from "./PersonalView";
import { RegeneratePanel } from "./RegeneratePanel";

/** Draft ids whose reveal has played in this app run (the studio remounts when the view changes). */
const revealedDrafts = new Set<number>();

/** Forgets the played reveals (tests only). */
export function resetRevealsForTests() {
  revealedDrafts.clear();
}

/**
 * "Couldn't summarise. Your events are safe." [Retry] after a failed pass 2
 * (the last draft stays). `onRetried` runs once the regenerate has started,
 * so the studio can reload and show it.
 */
export function FailedSummaryNotice({
  summary,
  onRetried,
  disabled = false,
}: {
  summary: SummaryEvent | null;
  onRetried: () => void;
  /** Unsaved edits: a new draft would replace the editor. */
  disabled?: boolean;
}) {
  const f = copy.studio.failed;
  const { busy, run } = useInFlight(null);
  const [retried, setRetried] = useState<SummaryEvent | null>(null);
  if (summary?.outcome !== "failed" || retried === summary) return null;
  return (
    <div role="alert" className="flex flex-wrap items-center gap-3 rounded-input border border-coral bg-coral-surface p-3">
      <p className="text-sm text-text">{f.body}</p>
      <PillButton
        variant="secondary"
        disabled={busy || disabled}
        onClick={() => {
          setRetried(summary);
          void run(() => regenerate(null)).then(onRetried);
        }}
      >
        {f.retry}
      </PillButton>
    </div>
  );
}

/**
 * Reviewing mode's studio: Client (By Status / By Project) or Personal view of
 * today's draft, the editor, the export bar, the finalized mark with Unmark,
 * and the Regenerate panel. Reloads on every `summary` event; the sections
 * reveal once after a Stop drafted this draft.
 */
export function ReportStudio({ summary }: { summary: SummaryEvent | null }) {
  const s = copy.studio;
  const command = useCommand();
  const [studio, setStudio] = useState<StudioView | null>(null);
  const [view, setView] = useState<ViewKind>("client");
  const [group, setGroup] = useState<GroupKind>("status");
  const [editing, setEditing] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [version, setVersion] = useState(0);
  const [settled, setSettled] = useState(false);
  const [revealId, setRevealId] = useState<number | null>(null);
  const unmark = useInFlight(null);
  const cancel = useInFlight(null);

  const load = useCallback(() => {
    void command(getStudio()).then((v) => {
      if (v) setStudio(v);
    });
  }, [command]);
  useEffect(load, [load, summary]);

  const draft = studio?.draft ?? null;
  const draftId = draft?.id ?? null;
  const regenerating = studio?.regenerating ?? false;
  // The reveal plays once per draft a Stop produced, per app run.
  useEffect(() => {
    if (draftId === null || summary?.source !== "stop" || summary.outcome !== "drafted") return;
    if (summary.draftId !== draftId || revealedDrafts.has(draftId)) return;
    revealedDrafts.add(draftId);
    setRevealId(draftId);
  }, [draftId, summary]);
  const reveal = !settled && revealId !== null && revealId === draftId;
  const settle = () => setSettled(true);

  return (
    <section aria-label={s.label} className="flex min-w-0 flex-col gap-4">
      <FailedSummaryNotice summary={summary} onRetried={load} disabled={dirty} />
      {draft && (
        <div className="relative flex flex-col gap-4">
          {regenerating && (
            <div className="flex items-center justify-between gap-3 rounded-input bg-marigold-surface px-3 py-2">
              <p role="status" className="text-sm font-semibold text-text">
                {s.regenerate.ribbon}
              </p>
              <PillButton variant="quiet" disabled={cancel.busy} onClick={() => void cancel.run(cancelRegenerate)}>
                {s.regenerate.cancel}
              </PillButton>
            </div>
          )}
          <div data-testid="draft-body" className="flex flex-col gap-4" style={regenerating ? { opacity: 0.5 } : undefined}>
            <div className="flex flex-wrap items-center gap-3">
              <Segmented
                label={s.view.label}
                value={view}
                onChange={(v) => {
                  settle();
                  setView(v);
                }}
                options={[
                  { value: "client", label: s.view.client },
                  { value: "personal", label: s.view.personal },
                ]}
              />
              {view === "client" && (
                <Segmented
                  label={s.group.label}
                  value={group}
                  onChange={(g) => {
                    settle();
                    setGroup(g);
                  }}
                  options={[
                    { value: "status", label: s.group.status },
                    { value: "project", label: s.group.project },
                  ]}
                />
              )}
              {!editing && (
                <PillButton
                  variant="quiet"
                  disabled={regenerating}
                  onClick={() => {
                    settle();
                    setEditing(true);
                  }}
                >
                  {s.edit}
                </PillButton>
              )}
            </div>
            {draft.finalizedAtMs !== null && (
              <p className="flex items-center gap-1 text-sm text-sage-ink">
                <span>{fill(s.finalized, { time: hhmm(draft.finalizedAtMs) }).trimEnd()}</span>
                <button
                  type="button"
                  disabled={unmark.busy}
                  onClick={() => void unmark.run(unmarkToday).then(load)}
                  className="wl-focus text-sm text-muted underline-offset-2 hover:underline"
                >
                  {s.unmark}
                </button>
              </p>
            )}
            {editing ? (
              <DraftEditor
                key={draft.id}
                draft={draft}
                onDirty={setDirty}
                onCancel={() => setEditing(false)}
                onSaved={() => {
                  setEditing(false);
                  setVersion((n) => n + 1);
                  load();
                }}
              />
            ) : view === "client" ? (
              <DraftView draftId={draft.id} group={group} version={version} reveal={reveal} />
            ) : (
              <PersonalView key={`${draft.id}-${version}`} draftId={draft.id} projects={draft.projects} />
            )}
          </div>
          <ExportBar
            draftId={draft.id}
            day={studio?.day ?? ""}
            view={view}
            group={group}
            locked={regenerating}
            unsaved={dirty}
            onFinalized={load}
          />
        </div>
      )}
      {studio && (
        <RegeneratePanel
          yesterdayRef={studio.yesterdayRef}
          sessions={studio.sessions}
          regenerating={regenerating}
          unsaved={dirty}
          onChanged={load}
        />
      )}
    </section>
  );
}
