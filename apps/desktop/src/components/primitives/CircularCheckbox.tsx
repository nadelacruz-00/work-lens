export function CircularCheckbox({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      onKeyDown={(e) => {
        if (e.key !== " ") return;
        e.preventDefault();
        if (!e.repeat) onChange(!checked);
      }}
      onKeyUp={(e) => {
        // Stops the browser's own click on Space release (it would toggle twice).
        if (e.key === " ") e.preventDefault();
      }}
      className={`wl-focus inline-flex size-6 items-center justify-center rounded-full border-2 transition-colors duration-[120ms] ${
        checked ? "border-accent bg-accent" : "border-muted bg-surface"
      }`}
    >
      {checked ? (
        <svg viewBox="0 0 16 16" className="size-3 text-canvas" aria-hidden="true">
          <path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
        </svg>
      ) : null}
    </button>
  );
}
