import { useEffect, useState } from "react";

// UI state only: "Show setup checklist" in Settings re-opens the collapsed
// checklist for this run of the app; nothing is persisted.
let forced = false;
const listeners = new Set<(open: boolean) => void>();

function set(next: boolean) {
  forced = next;
  for (const l of [...listeners]) l(next);
}

export const showSetupChecklist = () => set(true);
export const hideSetupChecklist = () => set(false);

/** Whether the checklist was asked for again after it collapsed. */
export function useChecklistForced(): boolean {
  const [open, setOpen] = useState(forced);
  useEffect(() => {
    listeners.add(setOpen);
    setOpen(forced);
    return () => {
      listeners.delete(setOpen);
    };
  }, []);
  return open;
}
