import { FirstRun } from "./FirstRun";
import { SessionCard } from "./SessionCard";
import { StartNotes } from "./StartNotes";
import { useSetup } from "./useSetup";

/** The session card with the first-run checklist and the Start notes. */
export function SetupSessionCard() {
  const model = useSetup();
  return <SessionCard setupSlot={<FirstRun model={model} />} startNotes={<StartNotes setup={model} />} />;
}
