import { copy } from "../copy";
import type { ConditionId, NoticePayload } from "../ipc/types";

/** Priority order (R19): the first active condition is the one the bar shows. */
export const CONDITION_ORDER: ConditionId[] = [
  "picking",
  "keystore_locked",
  "disk_full",
  "extension",
  "helper_outdated",
  "browser_link",
  "api_key",
  "credits_exhausted",
  "spending_cap",
  "frames_waiting",
  "capture_cap",
  "frames_lost",
];

const CORAL: ReadonlySet<ConditionId> = new Set(["keystore_locked", "disk_full", "frames_lost"]);

const fill = (template: string, values: Record<string, string | number | null>): string =>
  template.replace(/\{(\w+)\}/g, (_, k: string) => String(values[k] ?? ""));

/** The "extension too old" line: with the needed interface when known. Shared by the notice and the setup checklist. */
export function extensionTooOldText(need: number | null): string {
  const c = copy.notices.conditions.extension;
  return need === null ? c.too_old_unknown : fill(c.too_old, { need });
}

function textOf(id: ConditionId, payload: NoticePayload): string {
  const c = copy.notices.conditions;
  switch (id) {
    case "extension":
      if (payload.kind !== "extension") return c.extension.gone;
      if (payload.state === "too_old") return extensionTooOldText(payload.need);
      return fill(c.extension[payload.state], { need: payload.need });
    case "api_key":
      return payload.kind === "apiKey" && payload.state === "rejected" ? c.api_key.rejected : c.api_key.missing;
    case "frames_waiting": {
      const count = payload.kind === "framesWaiting" ? payload.count : 0;
      return count === 1 ? c.frames_waiting.one : fill(c.frames_waiting.other, { count });
    }
    case "frames_lost": {
      if (payload.kind !== "framesLost") return c.frames_lost.crash;
      return fill(c.frames_lost[payload.cause], { from: payload.from, to: payload.to });
    }
    default:
      return c[id];
  }
}

function actionOf(id: ConditionId, payload: NoticePayload): ConditionAction | undefined {
  const a = copy.notices.actions;
  switch (id) {
    case "keystore_locked":
    case "disk_full":
    case "frames_waiting":
      return { label: a.retry, run: "notice_action" };
    case "extension":
      return payload.kind === "extension" && payload.state === "not_paired"
        ? { label: a.repair, run: "notice_action" }
        : undefined;
    case "helper_outdated":
      return { label: a.openSettings, run: "open_settings", target: "browser-helper" };
    case "api_key":
      return { label: a.openSettings, run: "open_settings", target: "openrouter" };
    case "credits_exhausted":
      return { label: a.openOpenRouter, run: "open_link", target: "openrouter_credits" };
    case "spending_cap":
      return { label: a.raiseCap, run: "go_costs" };
    case "frames_lost":
      return { label: a.dismiss, run: "dismiss" };
    default:
      return undefined;
  }
}

export function conditionView(
  id: ConditionId,
  payload: NoticePayload,
): { text: string; tone: "marigold" | "coral"; action?: ConditionAction } {
  const action = actionOf(id, payload);
  return {
    text: textOf(id, payload),
    tone: CORAL.has(id) ? "coral" : "marigold",
    ...(action ? { action } : {}),
  };
}

export interface ConditionAction {
  label: string;
  run: "notice_action" | "dismiss" | "open_settings" | "open_link" | "go_costs";
  target?: string;
}
