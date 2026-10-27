// The state matrix (docs/design-states.md), one table row per cell. Each cell is rendered through
// the whole app from bridge-mock fixtures and asserts its exact copy (resolved from copy.ts, never
// typed here) inside the primitive the matrix assigns it: status bar, toast, modal or inline.
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import doc from "../../../docs/design-states.md?raw";
import { copy } from "./copy";
import { fill } from "./format";
import { pickMarkdownPath } from "./ipc/bridge";
import type {
  ConditionId,
  EvidenceView,
  FeedRowView,
  NoticeChange,
  NoticePayload,
  PairingState,
  SessionView,
} from "./ipc/types";
import { installBridgeMock, type BridgeMock } from "./test/bridge-mock";
import { calendarView, daySummary } from "./test/calendar-fixture";
import { costsView } from "./test/costs-fixture";
import { helperStatus, pairingState, privacyView, profile } from "./test/privacy-fixture";
import { sessionView } from "./test/session-fixture";
import {
  captureView,
  draftAt,
  flush,
  goTo,
  mountApp,
  openRouterView,
  openSettings,
  overview,
  setupState,
  studioView,
  type Handlers,
} from "./test/world";

vi.mock("./ipc/bridge");

type Primitive = "status bar" | "toast" | "modal" | "inline";
type Vars = Record<string, string | number>;
/**
 * A copy.ts constant by its dotted path, with its placeholders filled. `"label"` looks for an
 * accessible name (an `aria-label`) instead of text.
 */
type Ref = [path: string, vars?: Vars, by?: "text" | "label"];
/** One string on screen: a constant, or several that render as one text node. */
type Entry = Ref | Ref[];

interface Cell {
  id: string;
  screen: string;
  state: string;
  primitive: Primitive;
  /** Every string the cell must show, inside its primitive. */
  texts: Entry[];
  arrange?: Handlers;
  /** Steps after the app mounts (navigation, clicks, events). */
  go?: (b: BridgeMock) => Promise<void> | void;
  /** The first text is an EmptyState's headline. */
  empty?: true;
  /** Extra structural assertions beyond the copy. */
  check?: () => void;
}

const MIN = 60_000;
const at = (h: number, m: number) => new Date(2025, 9, 24, h, m).getTime();
const note = (seq: number, id: ConditionId, payload: NoticePayload = { kind: "none" }): NoticeChange => ({
  seq,
  id,
  active: true,
  payload,
});
const notices = (...active: NoticeChange[]): Handlers => ({
  get_notices: () => ({ seq: Math.max(0, ...active.map((a) => a.seq)), active }),
});
const recording = (over: Partial<SessionView> = {}) =>
  sessionView({ phase: "recording", sessionId: 1, startedAtMs: Date.now() - 10 * MIN, ...over });
const live = (extra: Handlers = {}): Handlers => ({ get_status: () => recording(), ...extra });
const reviewing = (extra: Handlers = {}): Handlers => ({
  get_day_overview: () => overview({ hasDraft: true }),
  get_studio: () => studioView(),
  ...extra,
});

const click = async (name: string | RegExp, role: "button" | "radio" = "button") => {
  fireEvent.click(screen.getByRole(role, { name }));
  await flush();
  await flush();
};

function lookup(path: string): unknown {
  return path.split(".").reduce<any>((o, k) => o?.[k], copy);
}
const refs = (e: Entry): Ref[] => (Array.isArray(e[0]) ? (e as Ref[]) : [e as Ref]);
function resolveRef([path, vars]: Ref): string {
  const raw = lookup(path);
  if (typeof raw !== "string") throw new Error(`copy.${path} is not a string constant`);
  return vars ? fill(raw, vars) : raw;
}

const BAR = "[role='status'][data-status-bar]";
const TOAST = "[role='region'][aria-label='Notifications']";
const MODAL = "[role='dialog']:not([aria-labelledby='settings-title'])";
function inside(el: Element, primitive: Primitive): boolean {
  const sel = { "status bar": BAR, toast: TOAST, modal: MODAL, inline: "" }[primitive];
  if (primitive === "inline") return !el.closest(`${BAR}, ${TOAST}, ${MODAL}`);
  return el.closest(sel) !== null;
}

// ---- Live Workspace --------------------------------------------------------------------------

const EVIDENCE: [string, EvidenceView, Ref][] = [
  ["captured", { kind: "captured", atMs: at(10, 42), app: "Zen", profile: null }, ["evidence.captured", { time: "10:42", app: "Zen" }]],
  [
    "captured-profile",
    { kind: "captured", atMs: at(10, 42), app: "Zen", profile: "Client A" },
    ["evidence.captured", { time: "10:42", app: "Zen" }],
  ],
  ["hidden-no-work-signal", { kind: "hidden", reason: "no_work_signal" }, ["evidence.hidden.no_work_signal"]],
  ["hidden-not-approved", { kind: "hidden", reason: "not_approved" }, ["evidence.hidden.not_approved"]],
  ["hidden-helper-offline", { kind: "hidden", reason: "helper_offline" }, ["evidence.hidden.helper_offline"]],
  ["hidden-app", { kind: "hidden", reason: "hidden_app" }, ["evidence.hidden.hidden_app"]],
  ["hidden-self", { kind: "hidden", reason: "self" }, ["evidence.hidden.self"]],
  ["waiting", { kind: "waiting" }, ["evidence.waiting"]],
  ["away", { kind: "away", sinceMs: at(12, 3) }, ["evidence.away", { time: "12:03" }]],
  ["paused-keystore", { kind: "paused", reason: "keystore_locked" }, ["evidence.paused.keystore_locked"]],
  ["paused-key-missing", { kind: "paused", reason: "key_missing" }, ["evidence.paused.key_missing"]],
  ["paused-key-rejected", { kind: "paused", reason: "key_rejected" }, ["evidence.paused.key_rejected"]],
  ["paused-spending-cap", { kind: "paused", reason: "spending_cap" }, ["evidence.paused.spending_cap"]],
  ["paused-disk-full", { kind: "paused", reason: "disk_full" }, ["evidence.paused.disk_full"]],
];

const row = (over: Partial<FeedRowView>): FeedRowView => ({
  kind: "visible",
  eventId: 1,
  startedAtMs: at(10, 42),
  endedAtMs: at(10, 52),
  app: "Nautilus",
  title: "Quarterly plan",
  reason: null,
  count: 1,
  ...over,
});


const fillOffline = (task: string, minutes: string) => {
  fireEvent.change(screen.getByLabelText(copy.live.offline.task), { target: { value: task } });
  fireEvent.change(screen.getByLabelText(copy.live.offline.minutes), { target: { value: minutes } });
};

const LIVE: Cell[] = [
  {
    id: "live.first-run",
    screen: "Live Workspace",
    state: "first-run",
    primitive: "inline",
    texts: [
      ["live.setup.title"],
      ["live.setup.key"],
      ["live.setup.extension"],
      ["live.setup.extensionHint"],
      ["live.setup.noProfile"],
      ["live.setup.approveNow"],
      ["live.setup.noKey"],
    ],
    arrange: {
      get_openrouter: () => openRouterView({ hasKey: false, keyVerified: false }),
      get_setup: () =>
        setupState({
          hasKey: false,
          keyVerified: false,
          extension: "missing",
          browsers: [{ family: "firefox", manifestInstalled: true, hostConnected: false, requested: false }],
          approvedCount: 0,
        }),
    },
  },
  {
    id: "live.empty",
    screen: "Live Workspace",
    state: "empty",
    primitive: "inline",
    texts: [
      ["live.rail.emptyTitle"],
      ["live.rail.emptyBody"],
      ["live.session.start"],
      ["live.rail.addTask"],
      ["live.rail.yesterday", { time: "17:42", n: 3 }],
    ],
    arrange: { get_day_overview: () => overview({ yesterday: { finalizedAtMs: new Date(2025, 9, 23, 17, 42).getTime(), projects: 3 } }) },
    empty: true,
  },
  {
    id: "live.empty.feed",
    screen: "Live Workspace",
    state: "empty · feed while recording",
    primitive: "inline",
    texts: [["feed.empty"]],
    arrange: live(),
    empty: true,
  },
  {
    id: "live.loading.connecting",
    screen: "Live Workspace",
    state: "loading · header pill",
    primitive: "inline",
    texts: [["session.linking"]],
    arrange: { get_status: () => sessionView({ linking: true }) },
  },
  {
    id: "live.loading.batch-progress",
    screen: "Live Workspace",
    state: "loading · summarising",
    primitive: "inline",
    texts: [["studio.progress.batch", { resolved: 3, total: 7 }], ["studio.progress.cancel"]],
    arrange: { get_status: () => sessionView({ phase: "summarizing", sessionId: 1 }), summary_progress: () => ({ resolved: 3, total: 7 }) },
  },
  {
    id: "live.loading.cancel-spills",
    screen: "Live Workspace",
    state: "loading · cancel spills batches",
    primitive: "status bar",
    texts: [["notices.conditions.frames_waiting.other", { count: 4 }]],
    arrange: {
      get_status: () => sessionView({ phase: "summarizing", sessionId: 1 }),
      summary_progress: () => ({ resolved: 3, total: 7 }),
      cancel_summary: () => undefined,
    },
    go: async (b) => {
      await click(copy.studio.progress.cancel);
      expect(b.calls.some((c) => c.cmd === "cancel_summary")).toBe(true);
      act(() => b.emit("notice", note(1, "frames_waiting", { kind: "framesWaiting", count: 4 })));
    },
  },
  {
    id: "live.partial.regenerating",
    screen: "Live Workspace",
    state: "partial · draft regenerating",
    primitive: "inline",
    texts: [["studio.regenerate.ribbon"]],
    arrange: reviewing({ get_studio: () => studioView({ regenerating: true }) }),
    check: () => expect(screen.getByTestId("draft-body")).toHaveStyle({ opacity: "0.5" }),
  },
  {
    id: "live.partial.frames-waiting",
    screen: "Live Workspace",
    state: "partial · frames waiting",
    primitive: "status bar",
    texts: [["notices.conditions.frames_waiting.other", { count: 3 }]],
    arrange: live(notices(note(1, "frames_waiting", { kind: "framesWaiting", count: 3 }))),
  },
  {
    id: "live.partial.capture-cap",
    screen: "Live Workspace",
    state: "partial · capture cap",
    primitive: "status bar",
    texts: [["notices.conditions.capture_cap"]],
    arrange: live(notices(note(1, "capture_cap"))),
  },
  {
    id: "live.error.keystore-locked",
    screen: "Live Workspace",
    state: "error · keystore locked",
    primitive: "status bar",
    texts: [["notices.conditions.keystore_locked"], ["notices.actions.retry"]],
    arrange: live(notices(note(1, "keystore_locked"))),
  },
  {
    id: "live.error.disk-full",
    screen: "Live Workspace",
    state: "error · disk full",
    primitive: "status bar",
    texts: [["notices.conditions.disk_full"], ["notices.actions.retry"]],
    arrange: live(notices(note(1, "disk_full"))),
  },
  {
    id: "live.error.extension-gone",
    screen: "Live Workspace",
    state: "error · extension gone",
    primitive: "status bar",
    texts: [["notices.conditions.extension.gone"]],
    arrange: live(notices(note(1, "extension", { kind: "extension", state: "gone", need: null, found: null }))),
  },
  {
    id: "live.error.extension-not-paired",
    screen: "Live Workspace",
    state: "error · extension not paired",
    primitive: "status bar",
    texts: [["notices.conditions.extension.not_paired"], ["notices.actions.repair"]],
    arrange: live(notices(note(1, "extension", { kind: "extension", state: "not_paired", need: null, found: null }))),
  },
  {
    id: "live.error.api-key-rejected",
    screen: "Live Workspace",
    state: "error · API key rejected",
    primitive: "status bar",
    texts: [["notices.conditions.api_key.rejected"], ["notices.actions.openSettings"]],
    arrange: live(notices(note(1, "api_key", { kind: "apiKey", state: "rejected" }))),
  },
  {
    id: "live.error.credits-exhausted",
    screen: "Live Workspace",
    state: "error · credits exhausted",
    primitive: "status bar",
    texts: [["notices.conditions.credits_exhausted"], ["notices.actions.openOpenRouter"]],
    arrange: live(notices(note(1, "credits_exhausted"))),
  },
  {
    id: "live.error.pass2-failed",
    screen: "Live Workspace",
    state: "error · pass 2 failed",
    primitive: "inline",
    texts: [["studio.failed.body"], ["studio.failed.retry"]],
    arrange: reviewing(),
    go: (b) => {
      act(() => b.emit("summary", { source: "stop", outcome: "failed", draftId: null, error: "server" }));
    },
    check: () => expect(screen.getByText("Shipped the Client A report")).toBeInTheDocument(),
  },
  {
    id: "live.error.batch-failed",
    screen: "Live Workspace",
    state: "error · batch failed_permanent",
    primitive: "inline",
    texts: [
      ["feed.failed.title", { ordinal: 4 }],
      ["feed.failed.retry"],
      ["feed.failed.useFallback"],
      ["feed.failed.discard"],
    ],
    arrange: live({
      get_failed_batches: () => [{ batchId: 9, ordinal: 4, frames: 3 }],
      get_openrouter: () => openRouterView({ fallbackModels: ["example/fallback"] }),
    }),
  },
  {
    id: "live.success.copy",
    screen: "Live Workspace",
    state: "success · Copy for Email",
    primitive: "toast",
    texts: [["studio.toasts.copied"]],
    arrange: (() => {
      let finalized: number | null = null;
      return reviewing({
        get_studio: () => {
          const s = studioView();
          return finalized === null ? s : { ...s, draft: { ...s.draft!, finalizedAtMs: finalized } };
        },
        copy_for_email: () => {
          finalized = draftAt;
          return { copied: true, text: null };
        },
      });
    })(),
    go: async () => {
      await click(copy.studio.exportBar.copy);
    },
    check: () => {
      expect(screen.getByText(fill(copy.studio.finalized, { time: "17:42" }).trim())).toBeInTheDocument();
      expect(screen.getByRole("button", { name: copy.studio.unmark })).toBeInTheDocument();
    },
  },
  {
    id: "live.success.export",
    screen: "Live Workspace",
    state: "success · Export Markdown",
    primitive: "toast",
    texts: [["studio.toasts.exported"]],
    arrange: reviewing({ export_markdown: () => null }),
    go: async () => {
      vi.mocked(pickMarkdownPath).mockResolvedValueOnce("/home/user/report.md");
      await click(copy.studio.exportBar.export);
    },
  },
  ...EVIDENCE.map(
    ([name, evidence, ref]): Cell => ({
      id: `live.evidence.${name}`,
      screen: "Live Workspace",
      state: `evidence · ${name}`,
      primitive: "inline",
      texts: name === "captured-profile" ? [[ref, ["evidence.profile", { profile: "Client A" }]]] : [ref],
      arrange: live({ get_evidence: () => evidence }),
    }),
  ),
  {
    id: "live.crash",
    screen: "Live Workspace",
    state: "crash / next launch",
    primitive: "status bar",
    texts: [["notices.conditions.frames_lost.crash", { from: "10:12", to: "10:40" }], ["notices.actions.dismiss"]],
    arrange: notices(note(1, "frames_lost", { kind: "framesLost", from: "10:12", to: "10:40", cause: "crash" })),
  },
  {
    id: "live.feed.captured",
    screen: "Live Workspace",
    state: "feed row · captured",
    primitive: "inline",
    texts: [["feed.chips.captured"]],
    arrange: live({ get_feed: () => ({ rows: [row({ kind: "captured" })], hasEarlier: false, cursor: null }) }),
  },
  {
    id: "live.feed.hidden",
    screen: "Live Workspace",
    state: "feed row · hidden with reason chip",
    primitive: "inline",
    texts: [["feed.hiddenRow", { app: "Terminal", duration: "10m" }], ["feed.chips.no_work_signal"]],
    arrange: live({
      get_feed: () => ({
        rows: [row({ kind: "hidden", app: "Terminal", title: null, reason: "no_work_signal" })],
        hasEarlier: false,
        cursor: null,
      }),
    }),
  },
  {
    id: "live.feed.folded",
    screen: "Live Workspace",
    state: "feed row · consecutive hidden rows folded",
    primitive: "inline",
    texts: [["feed.folded", { app: copy.feed.hiddenApp, count: 3, duration: "10m" }], ["feed.chips.hidden_app"]],
    arrange: live({
      get_feed: () => ({
        rows: [row({ kind: "hidden", app: null, title: null, reason: "hidden_app", count: 3 })],
        hasEarlier: false,
        cursor: null,
      }),
    }),
  },
  {
    id: "live.validation.name",
    screen: "Live Workspace",
    state: "manual task · name",
    primitive: "inline",
    texts: [["live.offline.nameRequired"]],
    go: async () => {
      fillOffline("", "30");
      await click(copy.live.offline.add);
    },
    check: () => expect(screen.queryByRole("dialog")).toBeNull(),
  },
  {
    id: "live.validation.minutes",
    screen: "Live Workspace",
    state: "manual task · minutes",
    primitive: "inline",
    texts: [["live.offline.minutesRange"]],
    go: async () => {
      fillOffline("Standup", "1441");
      await click(copy.live.offline.add);
    },
    check: () => expect(screen.queryByRole("dialog")).toBeNull(),
  },
  {
    id: "live.picker.bar",
    screen: "Live Workspace",
    state: "picker hand-off · picking",
    primitive: "status bar",
    texts: [["notices.conditions.picking"]],
    arrange: notices(note(1, "picking")),
  },
  {
    id: "live.picker.toast",
    screen: "Live Workspace",
    state: "picker hand-off · on return",
    primitive: "toast",
    texts: [["privacy.hidden.hiddenToast", { app: "Example Corp Notes" }]],
    arrange: { pick_window_to_hide: () => "Example Corp Notes" },
    go: async () => {
      await goTo("Privacy");
      await click(copy.privacy.hidden.choose);
    },
  },
  {
    id: "live.close.modal",
    screen: "Live Workspace",
    state: "window close while recording · no tray",
    primitive: "modal",
    texts: [
      ["window.quit.title"],
      ["window.quit.body"],
      ["window.quit.confirm"],
      ["window.quit.cancel"],
    ],
    arrange: live(),
    go: async (b) => {
      act(() => b.emit("close-requested", "recording"));
      await flush();
    },
  },
  {
    id: "live.close.modal-summarizing",
    screen: "Live Workspace",
    state: "window close while summarising",
    primitive: "modal",
    texts: [["window.quit.bodySummarizing"], ["window.quit.cancelSummarizing"]],
    arrange: { get_status: () => sessionView({ phase: "summarizing", sessionId: 1 }) },
    go: async (b) => {
      act(() => b.emit("close-requested", "summarizing"));
      await flush();
    },
  },
];

// ---- Privacy ---------------------------------------------------------------------------------

const toPrivacy = async () => goTo("Privacy");
const pending = profile({ id: 2, browser: "firefox", name: "Work", firstSeenMs: at(10, 42) });
const approved = profile({ id: 3, browser: "firefox", name: "Client A" });

const PRIVACY: Cell[] = [
  {
    id: "privacy.first-run",
    screen: "Privacy",
    state: "first-run",
    primitive: "inline",
    texts: [["privacy.profiles.empty"], ["privacy.helper.notInstalled"], ["privacy.helper.install"]],
    arrange: {
      get_helper_status: () => helperStatus(["missing", "missing"]),
      get_privacy: () => privacyView({ pairing: pairingState() }),
      get_pairing_state: () => pairingState(),
    },
    go: toPrivacy,
    empty: true,
  },
  {
    id: "privacy.empty.rules",
    screen: "Privacy",
    state: "empty · rules",
    primitive: "inline",
    texts: [["privacy.rules.empty"]],
    go: toPrivacy,
    empty: true,
  },
  {
    id: "privacy.empty.hidden-apps",
    screen: "Privacy",
    state: "empty · hidden apps",
    primitive: "inline",
    texts: [["privacy.hidden.empty"], ["privacy.hidden.choose"]],
    go: toPrivacy,
    empty: true,
  },
  {
    id: "privacy.partial.pairing-rows",
    screen: "Privacy",
    state: "partial · profiles asking to pair",
    primitive: "inline",
    texts: [
      ["privacy.profiles.asking"],
      ["privacy.profiles.approved"],
      ["privacy.profiles.approve"],
      ["privacy.profiles.ignore"],
      ["privacy.profiles.rename"],
      ["privacy.profiles.revoke"],
    ],
    arrange: (() => {
      const p = pairingState({ pending: [pending], approved: [approved], connectedBrowsers: ["firefox"] });
      return { get_pairing_state: () => p, get_privacy: () => privacyView({ pairing: p }) };
    })(),
    go: toPrivacy,
  },
  {
    id: "privacy.partial.revoke-modal",
    screen: "Privacy",
    state: "partial · Revoke with consequence",
    primitive: "modal",
    texts: [
      ["privacy.profiles.revokeModal.title", { profile: "Client A" }],
      ["privacy.profiles.revokeModal.body"],
      ["privacy.profiles.revokeModal.confirm"],
      ["privacy.profiles.revokeModal.cancel"],
    ],
    arrange: (() => {
      const p = pairingState({ approved: [approved], connectedBrowsers: ["firefox"] });
      return { get_pairing_state: () => p, get_privacy: () => privacyView({ pairing: p }) };
    })(),
    go: async () => {
      await toPrivacy();
      await click(fill(copy.privacy.profiles.revokeLabel, { profile: "Client A" }));
    },
  },
  {
    id: "privacy.error.not-connected",
    screen: "Privacy",
    state: "error · helper not connected",
    primitive: "inline",
    texts: [["privacy.helper.notConnected"], ["privacy.helper.install"]],
    arrange: (() => {
      const p = pairingState();
      return { get_pairing_state: () => p, get_privacy: () => privacyView({ pairing: p }) };
    })(),
    go: toPrivacy,
  },
  {
    id: "privacy.error.pairing-failed",
    screen: "Privacy",
    state: "error · pairing failed",
    primitive: "inline",
    texts: [["privacy.helper.pairingFailed"], ["privacy.helper.pairingFailedHelp"]],
    arrange: (() => {
      const p: PairingState = pairingState({ connectedBrowsers: ["firefox"], wrongBrowser: ["firefox"] });
      return { get_pairing_state: () => p, get_privacy: () => privacyView({ pairing: p }) };
    })(),
    go: toPrivacy,
  },
  {
    id: "privacy.success.approve-toast",
    screen: "Privacy",
    state: "success · Approve",
    primitive: "toast",
    texts: [["privacy.profiles.approvedToast", { profile: "Work" }]],
    arrange: (() => {
      const p = pairingState({ pending: [pending], connectedBrowsers: ["firefox"] });
      return {
        get_pairing_state: () => p,
        get_privacy: () => privacyView({ pairing: p }),
        approve_profile: () => pairingState({ approved: [pending], connectedBrowsers: ["firefox"], version: 2 }),
      };
    })(),
    go: async () => {
      await toPrivacy();
      await click(fill(copy.privacy.profiles.approveLabel, { profile: "Work" }));
    },
  },
  {
    id: "privacy.success.hide-toast",
    screen: "Privacy",
    state: "success · hide",
    primitive: "toast",
    texts: [["privacy.hidden.hiddenToast", { app: "Example Corp Notes" }]],
    arrange: { pick_window_to_hide: () => "Example Corp Notes" },
    go: async () => {
      await toPrivacy();
      await click(copy.privacy.hidden.choose);
    },
  },
  {
    id: "privacy.success.rule-toast",
    screen: "Privacy",
    state: "success · rule saved",
    primitive: "toast",
    texts: [["privacy.rules.saved"]],
    arrange: {
      add_rule: () => ({ id: 1, pattern: "example.com", kind: "url", mode: "substring", projectId: 1, project: "Client A" }),
    },
    go: async () => {
      await toPrivacy();
      fireEvent.change(screen.getByLabelText(copy.privacy.rules.pattern), { target: { value: "example.com" } });
      fireEvent.change(screen.getByLabelText(copy.privacy.rules.project), { target: { value: "1" } });
      await click(copy.privacy.rules.add);
    },
  },
];

// ---- Costs -----------------------------------------------------------------------------------

const toCosts = async () => goTo("Costs");

const COSTS: Cell[] = [
  {
    id: "costs.first-run",
    screen: "Costs",
    state: "first-run",
    primitive: "inline",
    texts: [["costs.firstRun"], ["costs.headline", { usd: "0.00" }], ["costs.contextFirstRun", { cap: "15.00" }]],
    empty: true,
    arrange: { get_costs: () => costsView({ monthUsd: 0, monthCalls: 0, monthTokens: 0, bars: [{ label: "1", usd: 0 }], rows: [] }) },
    go: toCosts,
    check: () => expect(document.querySelectorAll("[data-bar]")).toHaveLength(1),
  },
  {
    id: "costs.loading",
    screen: "Costs",
    state: "loading · skeleton bars",
    primitive: "inline",
    texts: [],
    arrange: { get_costs: () => new Promise(() => undefined) },
    go: toCosts,
    check: () => {
      expect(screen.getByTestId("costs-skeleton")).toHaveAttribute("aria-hidden", "true");
      expect(document.querySelectorAll("[data-skeleton-bar]").length).toBeGreaterThan(1);
    },
  },
  {
    id: "costs.partial.unknown",
    screen: "Costs",
    state: "partial · cost unknown",
    primitive: "inline",
    texts: [["costs.unknown", { n: 2 }]],
    arrange: { get_costs: () => costsView({ unknownCostCalls: 2 }) },
    go: toCosts,
  },
  {
    id: "costs.error.load-failed",
    screen: "Costs",
    state: "error · read failed",
    primitive: "inline",
    texts: [["costs.loadFailed"], ["costs.retry"]],
    arrange: {
      get_costs: () => {
        throw { code: "store", message: copy.commandErrors.store };
      },
    },
    go: toCosts,
  },
  {
    id: "costs.error.api-key-global",
    screen: "Costs",
    state: "error · API key rejected applies globally",
    primitive: "status bar",
    texts: [["notices.conditions.api_key.rejected"]],
    arrange: notices(note(1, "api_key", { kind: "apiKey", state: "rejected" })),
    go: toCosts,
  },
  {
    id: "costs.success",
    screen: "Costs",
    state: "success · chart and table",
    primitive: "inline",
    texts: [
      ["costs.headline", { usd: "12.40" }],
      ["costs.context", { cap: "15.00", tokens: "128k", calls: 42 }],
      ["costs.columns.date"],
      ["costs.columns.cost"],
    ],
    go: toCosts,
    check: () => expect(screen.getByRole("img", { name: /Spend per day/ })).toBeInTheDocument(),
  },
  {
    id: "costs.success.cap-reached",
    screen: "Costs",
    state: "success · spending cap reached",
    primitive: "status bar",
    texts: [["notices.conditions.spending_cap"], ["notices.actions.raiseCap"]],
    arrange: notices(note(1, "spending_cap")),
    go: toCosts,
  },
];

// ---- Calendar --------------------------------------------------------------------------------

const toCalendar = async () => goTo("Calendar");
const DAYS = ["2025-10-20", "2025-10-21", "2025-10-22", "2025-10-23", "2025-10-24", "2025-10-25", "2025-10-26"];

const CALENDAR: Cell[] = [
  {
    id: "calendar.first-week",
    screen: "Calendar",
    state: "first-week",
    primitive: "inline",
    texts: [["calendar.firstWeek"], ["calendar.ring.label", { h: 0, capacity: 40 }, "label"]],
    empty: true,
    arrange: { get_calendar: () => calendarView({ days: DAYS.map((d) => daySummary(d)), weekMinutes: 0, projects: [] }) },
    go: toCalendar,
    check: () => expect(document.querySelector("[data-today]")).toHaveAttribute("data-day", "2025-10-24"),
  },
  {
    id: "calendar.partial.away",
    screen: "Calendar",
    state: "partial · away gaps",
    primitive: "inline",
    texts: [["calendar.away", { n: 42 }]],
    arrange: {
      get_calendar: () =>
        calendarView({
          days: DAYS.map((d, i) =>
            i === 3
              ? daySummary(d, 480, {
                  work: [{ startMs: at(9, 0) - MIN * 1440, endMs: at(12, 0) - MIN * 1440 }],
                  away: [{ startMs: at(12, 0) - MIN * 1440, endMs: at(12, 42) - MIN * 1440 }],
                })
              : daySummary(d, i < 3 ? 480 : 0),
          ),
        }),
    },
    go: toCalendar,
  },
  {
    id: "calendar.empty.projects",
    screen: "Calendar",
    state: "empty · no project time",
    primitive: "inline",
    texts: [["calendar.noProjects"]],
    arrange: { get_calendar: () => calendarView({ projects: [] }) },
    go: toCalendar,
    empty: true,
  },
  {
    id: "calendar.success",
    screen: "Calendar",
    state: "success · grid, ring, breakdown",
    primitive: "inline",
    texts: [["calendar.ring.label", { h: 32, capacity: 40 }, "label"], ["calendar.projects"]],
    go: toCalendar,
    check: () => expect(screen.getByRole("radiogroup", { name: copy.calendar.grid.label })).toBeInTheDocument(),
  },
  {
    id: "calendar.success.overwork",
    screen: "Calendar",
    state: "success · overwork notice above the grid",
    primitive: "inline",
    texts: [["calendar.overwork.week", { h: 45, capacity: 40 }]],
    arrange: { get_calendar: () => calendarView({ weekMinutes: 2700, overwork: { kind: "week", minutes: 2700, day: null } }) },
    go: toCalendar,
  },
];

// ---- Settings --------------------------------------------------------------------------------

const keyLine = (id: string, result: unknown, ref: Ref, extra: Ref[] = []): Cell => ({
  id,
  screen: "Settings",
  state: "first-run · Test key result",
  primitive: "inline",
  texts: [ref, ...extra],
  arrange: { test_key: () => result },
  go: async () => {
    await openSettings();
    await click(copy.settings.openrouter.testKey);
  },
});

const SETTINGS: Cell[] = [
  {
    id: "settings.first-run.key-field",
    screen: "Settings",
    state: "first-run · OpenRouter key field",
    primitive: "inline",
    texts: [["settings.openrouter.keyLabel"], ["settings.openrouter.saveKey"]],
    arrange: { get_openrouter: () => openRouterView({ hasKey: false, keyVerified: false }) },
    go: async () => {
      await openSettings();
    },
  },
  keyLine("settings.first-run.works-limit", { result: "works", usageUsd: 12.4, limitUsd: 20 }, [
    "settings.openrouter.worksLimit",
    { usage: "12.40", limit: "20.00" },
  ]),
  keyLine("settings.first-run.works-no-limit", { result: "works", usageUsd: 1, limitUsd: null }, ["settings.openrouter.worksNoLimit"]),
  keyLine("settings.first-run.rejected", { result: "rejected" }, ["settings.openrouter.rejected"]),
  keyLine("settings.first-run.unreachable", { result: "unreachable" }, ["settings.openrouter.unreachable"], [["settings.openrouter.retry"]]),
  {
    id: "settings.error.browser-rows",
    screen: "Settings",
    state: "error · per-browser helper rows",
    primitive: "inline",
    texts: [
      ["settings.helper.install"],
      ["settings.helper.reinstall"],
      ["settings.helper.missing"],
      ["settings.helper.outdated"],
    ],
    arrange: {
      get_helper_status: () => ({
        appVersion: "0.1.0",
        hostVersion: "0.0.9",
        browsers: [
          { family: "chromium", state: "missing" },
          { family: "firefox", state: "outdated", reason: "hostVersion" },
        ],
      }),
    },
    go: async () => {
      await openSettings();
    },
  },
  {
    id: "settings.error.no-browser",
    screen: "Settings",
    state: "error · no supported browser",
    primitive: "inline",
    texts: [["settings.helper.none"]],
    arrange: { get_helper_status: () => ({ appVersion: "0.1.0", hostVersion: null, browsers: [] }) },
    go: async () => {
      await openSettings();
    },
  },
  {
    id: "settings.error.openrouter-load",
    screen: "Settings",
    state: "error · OpenRouter read failed",
    primitive: "inline",
    texts: [["settings.openrouter.loadFailed"], ["settings.openrouter.reload"]],
    arrange: {
      get_openrouter: () => {
        throw { code: "store", message: copy.commandErrors.store };
      },
    },
    go: async () => {
      await openSettings();
    },
  },
  {
    id: "settings.error.capture-load",
    screen: "Settings",
    state: "error · capture read failed",
    primitive: "inline",
    texts: [["settings.capture.loadFailed"], ["settings.capture.reload"]],
    arrange: {
      get_capture_settings: () => {
        throw { code: "store", message: copy.commandErrors.store };
      },
    },
    go: async () => {
      await openSettings();
    },
  },
  {
    id: "settings.error.capture-bounds",
    screen: "Settings",
    state: "error · capture value out of bounds",
    primitive: "inline",
    texts: [["settings.capture.errors.scale"]],
    go: async () => {
      await openSettings();
      fireEvent.change(screen.getByLabelText(copy.settings.capture.scale), { target: { value: "5" } });
      await click(copy.settings.capture.save);
    },
  },
  {
    id: "settings.partial.idle-needs-extension",
    screen: "Settings",
    state: "partial · idle threshold needs the extension",
    primitive: "inline",
    texts: [["settings.capture.needsExtension"]],
    arrange: { get_capture_settings: () => captureView({ idleMinutes: null }) },
    go: async () => {
      await openSettings();
    },
  },
];

export const CELLS: Cell[] = [...LIVE, ...PRIVACY, ...COSTS, ...CALENDAR, ...SETTINGS];

let bridge: BridgeMock;
beforeEach(() => {
  bridge = installBridgeMock();
  vi.mocked(pickMarkdownPath).mockReset();
  try {
    localStorage.clear();
  } catch {
    // no storage in this environment
  }
});
afterEach(() => bridge.reset());

describe("state matrix", () => {
  it("has a unique id per cell", () => {
    const ids = CELLS.map((c) => c.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it.each(CELLS.map((c) => [c.id, c] as const))("%s", async (_id, cell) => {
    await mountApp(bridge, cell.arrange);
    await cell.go?.(bridge);
    await flush();
    for (const entry of cell.texts) {
      const parts = refs(entry);
      const text = parts.map(resolveRef).join("");
      const byLabel = parts[0]?.[2] === "label";
      const hits = await waitFor(() => (byLabel ? screen.getAllByLabelText(text) : screen.getAllByText(text)));
      const placed = hits.filter((el) => inside(el, cell.primitive));
      expect(placed.length, `"${text}" (${parts[0]?.[0]}) inside ${cell.primitive}`).toBeGreaterThan(0);
    }
    if (cell.empty) {
      const head = screen.getAllByText(resolveRef(refs(cell.texts[0]!)[0]!)).find((el) => inside(el, cell.primitive));
      expect(head?.closest("[data-empty]"), "headline is an EmptyState").not.toBeNull();
    }
    cell.check?.();
  });
});

describe("docs/design-states.md", () => {
  it("has a row per cell naming its test", () => {
    for (const c of CELLS) expect(doc, `row for ${c.id}`).toContain(`\`${c.id}\``);
  });
  it("names every copy constant its cell shows, and only constants that exist", () => {
    const lines = doc.split("\n");
    const cols = (l: string) => l.split("|").slice(1, -1).map((cell: string) => cell.trim());
    const header = cols(lines.find((l: string) => l.startsWith("| Screen |")) ?? "");
    const primitiveCol = header.indexOf("Primitive");
    expect(primitiveCol, "the table has a Primitive column").toBeGreaterThan(-1);
    for (const c of CELLS) {
      const line = lines.find((l: string) => l.includes(`\`${c.id}\``)) ?? "";
      for (const [path] of c.texts.flatMap(refs)) {
        expect(lookup(path), `copy.${path} exists`).toBeTypeOf("string");
        expect(line, `${c.id} names copy.${path}`).toContain(`copy.${path}`);
      }
      expect(cols(line)[primitiveCol], `${c.id}'s Primitive column`).toBe(c.primitive);
    }
  });
});
