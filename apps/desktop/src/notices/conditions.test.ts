import { describe, expect, it } from "vitest";
import type { ConditionId, NoticePayload } from "../ipc/types";
import { conditionView } from "./conditions";

const none: NoticePayload = { kind: "none" };
const ext = (state: "gone" | "not_paired" | "too_old" | "unsupported", need: number | null = null): NoticePayload => ({
  kind: "extension",
  state,
  need,
  found: null,
});
const cases: [ConditionId, NoticePayload, string, "marigold" | "coral", string?, string?, string?][] = [
  ["picking", none, "Pick a window on screen…", "marigold"],
  ["keystore_locked", none, "Keystore locked; capture paused", "coral", "Retry", "notice_action"],
  ["disk_full", none, "Disk full; capture paused", "coral", "Retry", "notice_action"],
  ["extension", ext("gone"), "Extension not running", "marigold"],
  ["extension", ext("not_paired"), "Pairing failed; reinstall extension", "marigold", "Re-pair", "notice_action"],
  ["extension", ext("too_old", 3), "Update the WorkLens extension (need interface 3)", "marigold"],
  ["extension", ext("unsupported"), "Degraded: no window hook. Install the WorkLens extension", "marigold"],
  ["extension", ext("too_old"), "Update the WorkLens extension", "marigold"],
  ["helper_outdated", none, "Browser helper outdated", "marigold", "Open Settings", "open_settings", "browser-helper"],
  ["browser_link", none, "Browser listener not running; browser windows stay hidden", "marigold"],
  ["api_key", { kind: "apiKey", state: "missing" }, "API key missing · capture paused", "marigold", "Open Settings", "open_settings", "openrouter"],
  ["api_key", { kind: "apiKey", state: "rejected" }, "API key rejected · capture paused", "marigold", "Open Settings", "open_settings", "openrouter"],
  ["credits_exhausted", none, "OpenRouter credits exhausted · capture paused", "marigold", "Open OpenRouter", "open_link", "openrouter_credits"],
  ["spending_cap", none, "Spending cap reached · recording paused", "marigold", "Raise cap", "go_costs"],
  ["frames_waiting", { kind: "framesWaiting", count: 1 }, "1 frame waiting encrypted", "marigold", "Retry", "notice_action"],
  ["frames_waiting", { kind: "framesWaiting", count: 4 }, "4 frames waiting encrypted", "marigold", "Retry", "notice_action"],
  ["capture_cap", none, "Capture cap reached", "marigold"],
  ["frames_lost", { kind: "framesLost", from: "09:00", to: "09:30", cause: "crash" }, "Frames from 09:00–09:30 were lost; your events were kept", "coral", "Dismiss", "dismiss"],
  ["frames_lost", { kind: "framesLost", from: "09:00", to: "09:30", cause: "encryption" }, "Frames from 09:00 lost (encryption error)", "coral", "Dismiss", "dismiss"],
];

describe("conditionView", () => {
  it.each(cases)("%s: %s", (id, payload, text, tone, label, run, target) => {
    const v = conditionView(id, payload);
    expect(v.text).toBe(text);
    expect(v.tone).toBe(tone);
    if (label === undefined) expect(v.action).toBeUndefined();
    else expect(v.action).toEqual({ label, run, ...(target ? { target } : {}) });
  });
});
