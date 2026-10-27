// The whole app against bridge-mock fixtures: `mountApp({ get_status: () => ... })` serves a quiet
// idle day with every read command answered, then lets the caller replace any of them. Used by
// states.test.tsx and a11y.test.tsx (call `installBridgeMock()` and `vi.mock("../ipc/bridge")` there).
import { act, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import type { CaptureSettingsView, DayOverview, OpenRouterView, SetupState, StudioView } from "../ipc/types";
import type { BridgeMock } from "./bridge-mock";
import { calendarView } from "./calendar-fixture";
import { costsView } from "./costs-fixture";
import { helperStatus, pairingState, privacyView } from "./privacy-fixture";
import { mockWidth, sessionView } from "./session-fixture";

export const flush = () => act(async () => {});

export const TODAY = "2025-10-24";
export const draftAt = new Date(2025, 9, 24, 17, 42).getTime();

export const overview = (over: Partial<DayOverview> = {}): DayOverview => ({
  today: TODAY,
  hasDraft: false,
  yesterday: null,
  ...over,
});

export const studioView = (over: Partial<StudioView> = {}): StudioView => ({
  day: TODAY,
  draft: {
    id: 7,
    createdAtMs: draftAt,
    finalizedAtMs: null,
    done: [{ text: "Shipped the Client A report", projectId: 1 }],
    inProgress: [{ text: "Reviewing Project B", projectId: null }],
    upNext: [],
    projects: [
      { id: 1, name: "Client A" },
      { id: 2, name: "Project B" },
    ],
  },
  regenerating: false,
  yesterdayRef: null,
  sessions: [],
  ...over,
});

export const setupState = (over: Partial<SetupState> = {}): SetupState => ({
  hasKey: true,
  keyVerified: true,
  extension: "connected",
  extensionNeed: null,
  helper: { appVersion: "0.1.0", hostVersion: "0.1.0", browsers: [{ family: "firefox", state: "installed" }] },
  browsers: [{ family: "firefox", manifestInstalled: true, hostConnected: true, requested: true }],
  approvedCount: 1,
  ...over,
});

export const openRouterView = (over: Partial<OpenRouterView> = {}): OpenRouterView => ({
  hasKey: true,
  keyVerified: true,
  model: "example/vision",
  fallbackModels: [],
  ...over,
});

export const captureView = (over: Partial<CaptureSettingsView> = {}): CaptureSettingsView => ({
  scale: 50,
  quality: 70,
  periodS: 60,
  idleMinutes: 5,
  ...over,
});

export type Handlers = Record<string, (args?: any) => unknown>;

/** Every read command answered with a quiet, fully set-up idle day. */
export function defaults(): Handlers {
  return {
    get_notices: () => ({ seq: 0, active: [] }),
    get_status: () => sessionView(),
    get_header: () => ({ costTodayUsd: 0.42, tokensToday: 1200, unknownCostCalls: 0, today: TODAY }),
    get_pairing_state: () => pairingState({ connectedBrowsers: ["firefox"] }),
    get_day_overview: () => overview(),
    get_feed: () => ({ rows: [], hasEarlier: false, cursor: null }),
    get_failed_batches: () => [],
    get_studio: () => studioView({ draft: null }),
    get_client_sections: () => [{ heading: "Completed", bullets: ["Shipped the Client A report"] }],
    get_personal: () => ({ projects: [], unassignedTitles: [], hiddenMinutes: 0, awayMinutes: 0, workMinutes: 0 }),
    get_evidence: () => ({ kind: "nothing" }),
    get_setup: () => setupState(),
    get_openrouter: () => openRouterView(),
    get_capture_settings: () => captureView(),
    get_privacy: () => privacyView(),
    get_helper_status: () => helperStatus(),
    get_costs: () => costsView(),
    get_calendar: () => calendarView(),
    summary_progress: () => null,
    test_key: () => ({ result: "works", usageUsd: 12.4, limitUsd: 20 }),
    open_link: () => undefined,
    notice_action: () => undefined,
    dismiss_notice: () => undefined,
  };
}

export async function mountApp(bridge: BridgeMock, over: Handlers = {}, width = 1440) {
  mockWidth(width);
  for (const [cmd, fn] of Object.entries({ ...defaults(), ...over })) bridge.handle(cmd, fn);
  const out = render(<App />);
  await flush();
  await flush();
  return out;
}

/** Click a side-navigation item (works in the full navigation and the rail). */
export async function goTo(name: "Live Workspace" | "Privacy" | "Costs" | "Calendar") {
  const nav = screen.getByRole("navigation", { name: "Views" });
  const button = [...nav.querySelectorAll("button")].find(
    (b) => (b.getAttribute("aria-label") ?? b.textContent ?? "").startsWith(name),
  );
  if (!button) throw new Error(`no nav item ${name}`);
  fireEvent.click(button);
  await flush();
  await flush();
}

export async function openSettings() {
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await flush();
  await flush();
}
