import { copy } from "../copy";
import { fill, hoursLabel } from "../format";

const SIZE = 160;
const STROKE = 14;
const R = (SIZE - STROKE) / 2;
const CIRC = 2 * Math.PI * R;

/**
 * This week's tracked hours over the weekly capacity: a plain SVG arc (full when over), the hours in
 * the serif figure and the capacity in mono. The wrapper is the one image with the accessible name.
 */
export function CapacityRing({ minutes, capacityHours }: { minutes: number; capacityHours: number }) {
  const r = copy.calendar.ring;
  const h = hoursLabel(minutes);
  const share = capacityHours > 0 ? Math.min(1, Math.max(0, minutes / (capacityHours * 60))) : 0;
  return (
    <div
      role="img"
      aria-label={fill(r.label, { h, capacity: capacityHours })}
      className="relative size-40 shrink-0"
    >
      <svg viewBox={`0 0 ${SIZE} ${SIZE}`} aria-hidden="true" className="size-full -rotate-90">
        <circle cx={SIZE / 2} cy={SIZE / 2} r={R} fill="none" strokeWidth={STROKE} className="stroke-hairline" />
        <circle
          data-fill
          cx={SIZE / 2}
          cy={SIZE / 2}
          r={R}
          fill="none"
          strokeWidth={STROKE}
          strokeLinecap={share > 0 && share < 1 ? "round" : "butt"}
          strokeDasharray={CIRC}
          strokeDashoffset={CIRC * (1 - share)}
          className={`stroke-accent ${share === 0 ? "opacity-0" : ""}`}
        />
      </svg>
      <div className="absolute inset-0 flex flex-col items-center justify-center">
        <span className="font-serif text-3xl font-semibold text-text">{fill(r.centre, { h })}</span>
        <span className="font-mono text-[13px] text-muted">{fill(r.of, { capacity: capacityHours })}</span>
      </div>
    </div>
  );
}
