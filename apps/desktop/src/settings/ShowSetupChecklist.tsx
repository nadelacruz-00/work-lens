import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { useNavIfMounted } from "../layout/nav";
import { showSetupChecklist } from "../state/setupChecklist";

/** Re-opens the first-run checklist on the Live Workspace. */
export function ShowSetupChecklist() {
  const nav = useNavIfMounted();
  return (
    <PillButton
      variant="quiet"
      className="self-start"
      onClick={() => {
        showSetupChecklist();
        nav?.go("live");
      }}
    >
      {copy.live.setup.show}
    </PillButton>
  );
}
