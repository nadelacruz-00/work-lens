import { useCallback, useEffect, useRef, useState, type DragEvent } from "react";
import { copy } from "../copy";
import { fill, formatDuration } from "../format";
import { assignTitle, getPersonal } from "../ipc/commands";
import type { PersonalView as PersonalDto, ProjectRef } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

const MIN = 60_000;
const DRAG_TYPE = "application/x-worklens-title";

/**
 * The Personal view: time per project, hidden and away time, and the
 * unassigned titles. A title is assigned to a project by dragging its chip
 * onto a project row or with its "Assign to…" select (the keyboard path);
 * either writes a title rule.
 */
export function PersonalView({ draftId, projects }: { draftId: number; projects: ProjectRef[] }) {
  const p = copy.studio.personal;
  const command = useCommand();
  const toast = useToast();
  const [data, setData] = useState<PersonalDto | null>(null);
  const [over, setOver] = useState<number | null>(null);
  const dragged = useRef<string | null>(null);

  const load = useCallback(() => {
    void command(getPersonal(draftId)).then((d) => {
      if (d) setData(d);
    });
  }, [command, draftId]);
  useEffect(load, [load]);

  const assign = (title: string, projectId: number) => {
    void command(assignTitle(title, projectId).then(() => true)).then((ok) => {
      if (!ok) return;
      toast.push(copy.studio.toasts.ruleSaved);
      load();
    });
  };

  const onDrop = (e: DragEvent, projectId: number) => {
    e.preventDefault();
    setOver(null);
    const title = dragged.current ?? e.dataTransfer.getData(DRAG_TYPE);
    dragged.current = null;
    if (title) assign(title, projectId);
  };

  if (!data) return null;
  return (
    <div className="flex flex-col gap-4">
      <ul className="flex flex-col gap-1 font-mono text-sm text-text">
        {data.projects.map((row) => {
          const target = row.id;
          const text = fill(p.row, { name: row.name, duration: formatDuration(row.minutes * MIN), percent: `${row.percent}%` });
          if (target === null) {
            return (
              <li key="unassigned" className="truncate px-2 py-1">
                {text}
              </li>
            );
          }
          return (
            <li
              key={target}
              onDragOver={(e) => {
                e.preventDefault();
                e.dataTransfer.dropEffect = "move";
                setOver(target);
              }}
              onDragLeave={() => setOver((cur) => (cur === target ? null : cur))}
              onDrop={(e) => onDrop(e, target)}
              className={`truncate rounded-input px-2 py-1 transition-colors duration-[120ms] ${
                over === target ? "bg-marigold-surface" : ""
              }`}
            >
              {text}
            </li>
          );
        })}
        <li className="px-2 py-1 text-muted">{fill(p.hidden, { duration: formatDuration(data.hiddenMinutes * MIN) })}</li>
        <li className="px-2 py-1 text-muted">{fill(p.away, { duration: formatDuration(data.awayMinutes * MIN) })}</li>
      </ul>
      {data.unassignedTitles.length > 0 && (
        <section className="flex flex-col gap-2">
          <h3 className="text-sm font-semibold text-text">{p.unassigned}</h3>
          <ul className="flex flex-col gap-2">
            {data.unassignedTitles.map((title, i) => (
              <li key={`${i}-${title}`} className="flex min-w-0 items-center gap-2">
                <span
                  draggable
                  onDragStart={(e) => {
                    dragged.current = title;
                    e.dataTransfer.setData(DRAG_TYPE, title);
                    e.dataTransfer.effectAllowed = "move";
                  }}
                  onDragEnd={() => {
                    dragged.current = null;
                    setOver(null);
                  }}
                  className="min-w-0 flex-1 cursor-grab truncate rounded-full border border-hairline bg-surface px-3 py-1 text-sm text-text"
                >
                  {title}
                </span>
                <select
                  aria-label={fill(p.assignLabel, { title })}
                  value=""
                  onChange={(e) => {
                    const id = Number(e.target.value);
                    if (id) assign(title, id);
                  }}
                  className="wl-focus h-8 max-w-[45%] rounded-input border border-muted bg-surface px-2 text-sm text-text"
                >
                  <option value="">{p.assignTo}</option>
                  {projects.map((proj) => (
                    <option key={proj.id} value={proj.id}>
                      {proj.name}
                    </option>
                  ))}
                </select>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
