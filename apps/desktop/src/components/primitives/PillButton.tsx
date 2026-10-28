import type { ButtonHTMLAttributes, Ref } from "react";

export type PillVariant = "primary" | "secondary" | "quiet";

const VARIANT: Record<PillVariant, string> = {
  // Canvas (cream) text on accent, by design decision 2026-10-28. At 3.2:1 it is
  // below AA for 14 px text; accepted for the brand look, and the label is bold.
  primary: "bg-accent text-canvas border border-transparent",
  secondary: "bg-transparent text-text border border-text",
  quiet: "bg-transparent text-accent-ink border border-transparent",
};

export function PillButton({
  variant,
  className = "",
  type = "button",
  ...rest
}: { variant: PillVariant; ref?: Ref<HTMLButtonElement> } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type={type}
      className={`wl-focus inline-flex h-10 items-center justify-center rounded-full px-5 text-sm font-semibold transition-colors duration-[120ms] disabled:opacity-50 ${VARIANT[variant]} ${className}`}
      {...rest}
    />
  );
}
