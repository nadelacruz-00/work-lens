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

/** "Couldn't summarise. Your events are safe." [Retry] after a failed pass 2 (the last draft stays). */
export function FailedSummaryNotice({ summary }: { summary: SummaryEvent | null }) {
  const f = copy.studio.failed;
  const { busy, run } = useInFlight(null);
  const [retried, setRetried] = useState<SummaryEvent | null>(null);
  if (summary?.outcome !== "failed" || retried === summary) return null;
  return (
    <div role="alert" className="flex flex-wrap items-center gap-3 rounded-input border border-coral bg-coral-surface p-3">
      <p className="text-sm text-text">{f.body}</p>
      <PillButton
        variant="secondary"
        disabled={busy}
        onClick={() => {
          setRetried(summary);
          void run(() => regenerate(null));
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
  const [revealed, setRevealed] = useState(false);
  const unmark = useInFlight(null);
  const cancel = useInFlight(null);

  const load = useCallback(() => {
    void command(getStudio()).then((v) => {
      if (v) setStudio(v);
    });
  }, [command]);
  useEffect(load, [load, summary]);

  const draft = studio?.draft ?? null;
  const regenerating = studio?.regenerating ?? false;
  const reveal =
    !revealed && summary?.source === "stop" && summary.outcome === "drafted" && draft !== null && summary.draftId === draft.id;
  const settle = () => setRevealed(true);

  return (
    <section aria-label={s.label} className="flex min-w-0 flex-col gap-4">
      <FailedSummaryNotice summary={summary} />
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
          onChanged={load}
        />
      )}
    </section>
  );
}
