import type { ReactNode } from "react";

/**
 * An empty or first-run cell: a headline, an optional body, optional actions and an optional mono
 * line. The headline is plain words in the system's voice: no illustration, no exclamation mark.
 * `variant="panel"` (default) is a serif heading for a column of its own (the studio rail);
 * `variant="line"` is the quiet muted sentence an empty list leaves inside its section.
 */
export function EmptyState({
  headline,
  body,
  actions,
  mono,
  variant = "panel",
}: {
  headline: ReactNode;
  body?: ReactNode;
  actions?: ReactNode;
  mono?: ReactNode;
  variant?: "panel" | "line";
}) {
  if (variant === "line") {
    return (
      <div data-empty className="flex min-w-0 flex-col gap-2">
        <p className="text-sm text-muted">{headline}</p>
        {body ? <p className="text-sm text-muted">{body}</p> : null}
        {actions ? <div className="flex flex-wrap gap-2">{actions}</div> : null}
        {mono ? <p className="font-mono text-[13px] text-muted">{mono}</p> : null}
      </div>
    );
  }
  return (
    <div data-empty className="flex min-w-0 flex-col gap-3">
      <h2 className="font-serif text-xl font-semibold text-text">{headline}</h2>
      {body ? <p className="text-sm text-text">{body}</p> : null}
      {actions ? <div className="flex flex-wrap gap-2">{actions}</div> : null}
      {mono ? <p className="font-mono text-sm text-muted">{mono}</p> : null}
    </div>
  );
}
