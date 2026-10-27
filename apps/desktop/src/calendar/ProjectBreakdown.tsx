import { EmptyState } from "../components/EmptyState";
import { copy } from "../copy";
import { formatDuration } from "../format";
import type { ProjectMinutesView } from "../ipc/types";

/** Horizontal bars, one per project, sized against the longest; mono minutes at the end. */
export function ProjectBreakdown({ projects }: { projects: ProjectMinutesView[] }) {
  if (projects.length === 0) return <EmptyState variant="line" headline={copy.calendar.noProjects} />;
  const max = Math.max(...projects.map((p) => p.minutes), 0);
  return (
    <ul className="flex min-w-0 flex-col gap-3">
      {projects.map((p) => (
        <li key={p.projectId ?? "unassigned"} className="flex min-w-0 flex-col gap-1">
          <div className="flex min-w-0 items-baseline justify-between gap-3">
            <span dir="auto" className="min-w-0 truncate text-sm text-text">
              {p.name}
            </span>
            <span className="shrink-0 font-mono text-[13px] text-muted">{formatDuration(p.minutes * 60_000)}</span>
          </div>
          <div aria-hidden="true" className="h-2 w-full rounded-full bg-hairline">
            <div
              data-bar
              className="h-full rounded-full bg-accent"
              style={{ width: `${max > 0 ? (p.minutes / max) * 100 : 0}%` }}
            />
          </div>
        </li>
      ))}
    </ul>
  );
}
