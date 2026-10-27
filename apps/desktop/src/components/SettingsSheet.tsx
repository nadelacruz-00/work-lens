import { useEffect, useRef } from "react";
import { copy } from "../copy";
import { SETTINGS_ORDER, isSettingsAnchor } from "../layout/nav";
import { settingsSections } from "../settings/registry";

const FOCUSABLE = "button, [href], input, select, textarea, [tabindex]:not([tabindex='-1'])";

/** The full-height right-side Settings panel; sections come from the registry. */
export function SettingsSheet(props: {
  open: boolean;
  anchor: string | null;
  /** Changes on each request to show a section, so the same anchor scrolls again. */
  request?: number;
  onClose: () => void;
}) {
  const { open, anchor, request = 0, onClose } = props;
  const dialog = useRef<HTMLElement>(null);
  const title = useRef<HTMLHeadingElement>(null);

  // Whoever had focus when the sheet opened. It is read during the opening
  // render on purpose: an effect or layout effect runs after the commit has
  // applied `inert` to the background, and in real browsers that blurs the
  // active element, so the opener would already be lost. The read is
  // idempotent (guarded by `wasOpen`), so StrictMode's second render is safe.
  const opener = useRef<HTMLElement | null>(null);
  const wasOpen = useRef(false);
  if (open && !wasOpen.current) {
    const active = document.activeElement;
    opener.current = active instanceof HTMLElement && active !== document.body ? active : null;
  }
  wasOpen.current = open;

  // Give focus back on close (after `inert` is gone from the background).
  useEffect(() => {
    if (!open) return;
    return () => opener.current?.focus();
  }, [open]);

  // Opening, or asking for another section while open, lands on that section.
  useEffect(() => {
    if (!open) return;
    const section = anchor && isSettingsAnchor(anchor) ? document.getElementById(`settings-${anchor}`) : null;
    if (section) {
      section.scrollIntoView?.({ block: "start" });
      section.querySelector<HTMLElement>("h3")?.focus();
    } else {
      title.current?.focus();
    }
  }, [open, anchor, request]);

  // Document-level so Tab is trapped wherever focus has strayed.
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Tab") return;
      const items = [...(dialog.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])];
      const first = items[0];
      const last = items[items.length - 1];
      if (!first || !last) return;
      const at = document.activeElement;
      // A notice modal opened from the sheet owns Tab while focus is in it.
      if (e.defaultPrevented || (at?.closest('[aria-modal="true"]') ?? dialog.current) !== dialog.current) return;
      // A non-tabbable element (the title, a section heading) counts as outside the tab order.
      const inside = at instanceof HTMLElement && items.includes(at);
      if (e.shiftKey && (at === first || !inside)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (at === last || !inside)) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [open]);

  if (!open) return null;
  return (
    <div className="fixed inset-0 z-30 bg-text/30" onMouseDown={onClose}>
      <aside
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-title"
        onMouseDown={(e) => e.stopPropagation()}
        className="wl-fade fixed inset-y-0 right-0 flex w-[min(32rem,100vw)] flex-col border-l border-hairline bg-surface"
      >
        <div className="flex h-14 shrink-0 items-center justify-between border-b border-hairline px-5">
          <h2 id="settings-title" ref={title} tabIndex={-1} className="font-serif text-xl text-text">
            {copy.shell.settings.title}
          </h2>
          <button
            type="button"
            aria-label={copy.shell.settings.close}
            onClick={onClose}
            className="wl-focus flex size-10 items-center justify-center rounded-full text-text"
          >
            <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
              <path d="M3 3l10 10M13 3L3 13" />
            </svg>
          </button>
        </div>
        <div className="flex-1 overflow-y-auto p-5">
          {SETTINGS_ORDER.map((a) => {
            const s = settingsSections[a];
            return (
              <section key={a} id={`settings-${a}`} aria-labelledby={`settings-${a}-title`} className="mb-6">
                <h3 id={`settings-${a}-title`} tabIndex={-1} className="mb-3 font-serif text-lg text-text">
                  {s.title}
                </h3>
                {s.body}
              </section>
            );
          })}
        </div>
      </aside>
    </div>
  );
}
