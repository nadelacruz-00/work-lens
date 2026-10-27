import type { ReactNode } from "react";

export type ChipTone = "neutral" | "sage" | "marigold" | "coral";

const TONE: Record<ChipTone, string> = {
  neutral: "bg-surface border-muted text-text",
  sage: "bg-surface border-sage text-sage-ink",
  marigold: "bg-marigold-surface border-marigold text-text",
  coral: "bg-coral-surface border-coral text-coral-ink",
};

/** `description` is the chip's accessible description (and its tooltip). */
export function Chip({
  tone,
  children,
  onClick,
  description,
}: {
  tone: ChipTone;
  children: ReactNode;
  onClick?: () => void;
  description?: string;
}) {
  const base = `inline-flex items-center rounded-full border px-3 py-0.5 text-xs font-semibold ${TONE[tone]}`;
  if (!onClick)
    return (
      <span className={base} title={description}>
        {children}
      </span>
    );
  return (
    <button type="button" onClick={onClick} title={description} className={`wl-focus transition-colors duration-[120ms] ${base}`}>
      {children}
    </button>
  );
}
