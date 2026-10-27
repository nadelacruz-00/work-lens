import type { ButtonHTMLAttributes, Ref } from "react";

export type PillVariant = "primary" | "secondary" | "quiet";

const VARIANT: Record<PillVariant, string> = {
  primary: "bg-accent text-text border border-transparent",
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
