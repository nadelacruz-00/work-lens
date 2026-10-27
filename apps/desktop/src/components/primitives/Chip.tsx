import { useId, type ReactNode } from "react";

export type ChipTone = "neutral" | "sage" | "marigold" | "coral";

const TONE: Record<ChipTone, string> = {
  neutral: "bg-surface border-muted text-text",
  sage: "bg-surface border-sage text-sage-ink",
  marigold: "bg-marigold-surface border-marigold text-text",
  coral: "bg-coral-surface border-coral text-coral-ink",
};

/** `description` is read after the label and shown as a tooltip. */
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
  const descId = useId();
  const base = `inline-flex items-center rounded-full border px-3 py-0.5 text-xs font-semibold ${TONE[tone]}`;
  const described = description ? { "aria-describedby": descId, title: description } : {};
  const note = description ? (
    <span id={descId} className="sr-only">
      {description}
    </span>
  ) : null;
  if (!onClick)
    return (
      <>
        <span className={base} {...described}>
          {children}
        </span>
        {note}
      </>
    );
  return (
    <>
      <button type="button" onClick={onClick} className={`wl-focus transition-colors duration-[120ms] ${base}`} {...described}>
        {children}
      </button>
      {note}
    </>
  );
}
