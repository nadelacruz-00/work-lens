import { useId, type InputHTMLAttributes, type Ref } from "react";

export function TextField({
  label,
  value,
  onChange,
  error,
  className = "",
  "aria-describedby": describedBy,
  ...rest
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  error?: string;
  ref?: Ref<HTMLInputElement>;
} & Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange">) {
  const id = useId();
  const errorId = `${id}-error`;
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={id} className="text-sm font-semibold text-text">
        {label}
      </label>
      <input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        aria-invalid={error ? true : undefined}
        aria-describedby={[describedBy, error ? errorId : undefined].filter(Boolean).join(" ") || undefined}
        className={`wl-focus h-10 rounded-input border bg-surface px-3 text-sm text-text placeholder:text-placeholder ${
          error ? "border-coral" : "border-muted"
        } ${className}`}
        {...rest}
      />
      {error ? (
        <p id={errorId} className="text-sm text-coral-ink">
          {error}
        </p>
      ) : null}
    </div>
  );
}
