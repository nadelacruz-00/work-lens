import type { HTMLAttributes } from "react";
import { usePulseAllowed } from "../../hooks/usePulseAllowed";

export type DotTone = "accent" | "marigold" | "sage" | "coral";

const TONE: Record<DotTone, string> = {
  accent: "bg-accent",
  marigold: "bg-marigold",
  sage: "bg-sage",
  coral: "bg-coral",
};

export function StatusDot({
  tone,
  pulse,
  className = "",
  ...rest
}: { tone: DotTone; pulse: boolean } & HTMLAttributes<HTMLSpanElement>) {
  const allowed = usePulseAllowed();
  return (
    <span
      aria-hidden="true"
      className={`inline-block size-2.5 rounded-full ${TONE[tone]} ${pulse && allowed ? "wl-breathe" : ""} ${className}`}
      {...rest}
    />
  );
}
