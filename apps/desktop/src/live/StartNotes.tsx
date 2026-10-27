import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { useNav } from "../layout/nav";
import { APPROVE_STEP_ID } from "./FirstRun";
import type { SetupModel } from "./useSetup";

const c = copy.live.setup;

/** The soft lines under Start: Start itself stays enabled. */
export function StartNotes({ setup: model }: { setup: SetupModel }) {
  const { go } = useNav();
  const { setup, steps, open } = model;
  if (!setup) return null;
  const noProfile = setup.browsers.length > 0 && setup.approvedCount === 0;
  const noKey = steps ? !steps.key : !setup.keyVerified;
  const approveNow = () => {
    const target = open ? document.getElementById(APPROVE_STEP_ID) : null;
    if (target) target.scrollIntoView({ block: "nearest" });
    else go("privacy", "privacy-profiles");
  };
  return (
    <>
      {noProfile && (
        <div className="flex flex-wrap items-center gap-2 text-sm text-text">
          <span>{c.noProfile}</span>
          <PillButton variant="quiet" className="h-8 px-3" onClick={approveNow}>
            {c.approveNow}
          </PillButton>
        </div>
      )}
      {noKey && <p className="text-sm text-text">{c.noKey}</p>}
    </>
  );
}
