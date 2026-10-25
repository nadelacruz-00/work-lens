import type { ReactNode } from "react";

export type ChipTone = "neutral" | "sage" | "marigold" | "coral";

const TONE: Record<ChipTone, string> = {
  neutral: "bg-surface border-hairline text-text",
  sage: "bg-surface border-sage text-sage-ink",
  marigold: "bg-marigold-surface border-marigold text-text",
  coral: "bg-coral-surface border-coral text-coral-ink",
};

export function Chip({ tone, children, onClick }: { tone: ChipTone; children: ReactNode; onClick?: () => void }) {
  const base = `inline-flex items-center rounded-full border px-3 py-0.5 text-xs font-semibold ${TONE[tone]}`;
  if (!onClick) return <span className={base}>{children}</span>;
  return (
    <button type="button" onClick={onClick} className={`wl-focus transition-colors duration-[120ms] ${base}`}>
      {children}
    </button>
  );
}
