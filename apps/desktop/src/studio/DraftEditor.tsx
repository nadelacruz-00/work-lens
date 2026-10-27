import { useEffect, useRef, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill } from "../format";
import { saveDraft } from "../ipc/commands";
import type { DraftView, ItemView } from "../ipc/types";
import { useInFlight } from "../live/useInFlight";

type ListKey = "done" | "inProgress" | "upNext";
const LISTS: ListKey[] = ["done", "inProgress", "upNext"];

interface Row extends ItemView {
  key: number;
}

const same = (a: Row[], b: ItemView[]) =>
  a.length === b.length && a.every((r, i) => r.text === b[i]?.text && r.projectId === b[i]?.projectId);

/**
 * The editable canvas: three status lists of text inputs; add and remove
 * items, then Save. `onDirty` reports unsaved edits (Copy is off meanwhile).
 */
export function DraftEditor({
  draft,
  onSaved,
  onCancel,
  onDirty,
}: {
  draft: DraftView;
  onSaved: () => void;
  onCancel: () => void;
  onDirty: (dirty: boolean) => void;
}) {
  const ed = copy.studio.editor;
  const next = useRef(0);
  const rows = (items: ItemView[]): Row[] => items.map((i) => ({ ...i, key: next.current++ }));
  const [lists, setLists] = useState<Record<ListKey, Row[]>>(() => ({
    done: rows(draft.done),
    inProgress: rows(draft.inProgress),
    upNext: rows(draft.upNext),
  }));
  const { busy, run } = useInFlight(null);
  const dirty = LISTS.some((k) => !same(lists[k], draft[k]));

  useEffect(() => {
    onDirty(dirty);
  }, [dirty, onDirty]);
  useEffect(() => () => onDirty(false), [onDirty]);

  const update = (k: ListKey, f: (rows: Row[]) => Row[]) => setLists((cur) => ({ ...cur, [k]: f(cur[k]) }));
  const plain = (k: ListKey): ItemView[] => lists[k].map(({ text, projectId }) => ({ text, projectId }));

  const save = () => {
    void run(() => saveDraft(draft.id, plain("done"), plain("inProgress"), plain("upNext")).then(() => true)).then(
      (ok) => {
        if (ok) onSaved();
      },
    );
  };

  return (
    <div className="flex flex-col gap-5">
      {LISTS.map((k) => {
        const section = copy.studio.sections[k];
        return (
          <fieldset key={k} className="flex flex-col gap-2">
            <legend className="font-serif text-lg font-semibold text-text">{section}</legend>
            {lists[k].map((row, i) => (
              <div key={row.key} className="flex items-center gap-2">
                <input
                  value={row.text}
                  aria-label={fill(ed.item, { section, n: i + 1 })}
                  onChange={(e) => {
                    const text = e.target.value;
                    update(k, (rs) => rs.map((r) => (r.key === row.key ? { ...r, text } : r)));
                  }}
                  className="wl-focus h-10 min-w-0 flex-1 rounded-input border border-muted bg-surface px-3 text-sm text-text"
                />
                <PillButton
                  variant="quiet"
                  aria-label={fill(ed.remove, { section, n: i + 1 })}
                  onClick={() => update(k, (rs) => rs.filter((r) => r.key !== row.key))}
                >
                  {"×"}
                </PillButton>
              </div>
            ))}
            <div>
              <PillButton
                variant="quiet"
                aria-label={fill(ed.addTo, { section })}
                onClick={() => update(k, (rs) => [...rs, { text: "", projectId: null, key: next.current++ }])}
              >
                {ed.add}
              </PillButton>
            </div>
          </fieldset>
        );
      })}
      <div className="flex gap-2">
        <PillButton variant="primary" disabled={busy} onClick={save}>
          {ed.save}
        </PillButton>
        <PillButton variant="secondary" onClick={onCancel}>
          {ed.cancel}
        </PillButton>
      </div>
    </div>
  );
}
