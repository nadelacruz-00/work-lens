import { copy } from "../../copy";

export function Badge({ count }: { count: number }) {
  return (
    <span
      role="img"
      aria-label={copy.shell.pending.replace("{count}", String(count))}
      className="inline-flex size-6 items-center justify-center rounded-full bg-accent font-mono text-xs font-semibold text-canvas"
    >
      {count}
    </span>
  );
}
