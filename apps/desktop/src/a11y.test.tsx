// Roles, live regions, focus ring and tab order across the rendered app (docs/design-states.md,
// "Accessibility notes"). The checks are structural; the Orca pass is in docs/probes/desktop-manual.md.
import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { copy } from "./copy";
import type { FeedRowView, NoticeChange } from "./ipc/types";
import { installBridgeMock, type BridgeMock } from "./test/bridge-mock";
import { calendarView } from "./test/calendar-fixture";
import { helperStatus, pairingState, privacyView, profile } from "./test/privacy-fixture";
import { sessionView } from "./test/session-fixture";
import {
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

let bridge: BridgeMock;
beforeEach(() => {
  bridge = installBridgeMock();
  try {
    localStorage.clear();
  } catch {
    // no storage here
  }
});
afterEach(() => bridge.reset());

const MIN = 60_000;
const at = (h: number, m: number) => new Date(2025, 9, 24, h, m).getTime();
const recording = () => sessionView({ phase: "recording", sessionId: 1, startedAtMs: Date.now() - 10 * MIN });
const note = (seq: number, id: NoticeChange["id"]): NoticeChange => ({ seq, id, active: true, payload: { kind: "none" } });
const hiddenRow = (over: Partial<FeedRowView> = {}): FeedRowView => ({
  kind: "hidden",
  eventId: 1,
  startedAtMs: at(10, 0),
  endedAtMs: at(10, 12),
  app: null,
  title: null,
  reason: "hidden_app",
  count: 3,
  ...over,
});
const reviewing = (extra: Handlers = {}): Handlers => ({
  get_day_overview: () => overview({ hasDraft: true }),
  get_studio: () =>
    studioView({
      yesterdayRef: { text: "Done: planning", source: "finalized", finalizedAtMs: at(17, 42) },
      sessions: [
        { id: 3, startedAtMs: at(9, 0), endedAtMs: at(12, 30) },
        { id: 4, startedAtMs: at(14, 0), endedAtMs: at(17, 15) },
      ],
    }),
  ...extra,
});

const TABBABLE = "button, a[href], input, select, textarea, summary, [role='button'], [role='checkbox'], [role='radio'], [tabindex]";
/** Everything a person can reach or press that lacks the focus-ring class. */
function withoutRing(root: ParentNode = document): string[] {
  return [...root.querySelectorAll<HTMLElement>(TABBABLE)]
    .filter((el) => el.getAttribute("tabindex") !== "-1" || /^(BUTTON|A|INPUT|SELECT|TEXTAREA)$/.test(el.tagName))
    .filter((el) => !el.classList.contains("wl-focus"))
    .filter((el) => !(el.tagName === "MAIN" || el.id === "settings-title" || /^H\d$/.test(el.tagName)))
    .map((el) => `${el.tagName.toLowerCase()} ${el.getAttribute("aria-label") ?? el.textContent?.slice(0, 40) ?? ""}`.trim());
}

describe("roles and live regions", () => {
  it("the status bar is role=status and aria-live=polite", async () => {
    await mountApp(bridge, { get_notices: () => ({ seq: 1, active: [note(1, "disk_full")] }) });
    const bar = document.querySelector<HTMLElement>("[role='status'].order-2");
    expect(bar).toHaveAttribute("aria-live", "polite");
    expect(bar).toHaveTextContent(copy.notices.conditions.disk_full);
  });

  it("a modal is role=dialog, traps Tab and returns focus to its opener", async () => {
    await mountApp(bridge, { get_status: recording });
    const opener = screen.getByRole("button", { name: copy.live.session.stop });
    opener.focus();
    act(() => bridge.emit("close-requested", "recording"));
    await flush();
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveAccessibleName(copy.window.quit.title);
    const buttons = within(dialog).getAllByRole("button");
    expect(dialog.contains(document.activeElement)).toBe(true);
    // Tab from the last control wraps to the first; Shift+Tab goes back.
    buttons[buttons.length - 1]!.focus();
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    expect(document.activeElement).toBe(buttons[0]);
    fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(buttons[buttons.length - 1]);
    // The rest of the app is not reachable.
    expect(document.querySelector("header")?.closest("[inert]")).not.toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await flush();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(opener).toHaveFocus();
  });

  it("segmented controls are radiogroups that move with the arrow keys", async () => {
    await mountApp(bridge);
    await goTo("Costs");
    const range = screen.getByRole("radiogroup", { name: copy.costs.range.label });
    const month = within(range).getByRole("radio", { name: copy.costs.range.month });
    expect(month).toHaveAttribute("aria-checked", "true");
    month.focus();
    fireEvent.keyDown(month, { key: "ArrowRight" });
    await flush();
    const year = within(range).getByRole("radio", { name: copy.costs.range.year });
    expect(year).toHaveAttribute("aria-checked", "true");
    expect(year).toHaveFocus();
    fireEvent.keyDown(year, { key: "ArrowLeft" });
    await flush();
    expect(within(range).getByRole("radio", { name: copy.costs.range.month })).toHaveAttribute("aria-checked", "true");

    await goTo("Calendar");
    const grid = screen.getByRole("radiogroup", { name: copy.calendar.grid.label });
    expect(within(grid).getAllByRole("radio")).toHaveLength(2);
    // Exactly one radio per group is in the tab order.
    expect(within(grid).getAllByRole("radio").filter((r) => r.tabIndex === 0)).toHaveLength(1);
  });

  it("the Studio view and group switches are radiogroups", async () => {
    await mountApp(bridge, reviewing());
    expect(screen.getByRole("radiogroup", { name: copy.studio.view.label })).toBeInTheDocument();
    expect(screen.getByRole("radiogroup", { name: copy.studio.group.label })).toBeInTheDocument();
  });

  it("Merge Day sessions and the rule's regex option are role=checkbox with aria-checked", async () => {
    await mountApp(bridge, reviewing());
    const first = screen.getByRole("checkbox", { name: "09:00–12:30" });
    expect(first).toHaveAttribute("aria-checked", "true");
    fireEvent.keyDown(first, { key: " " });
    expect(first).toHaveAttribute("aria-checked", "false");
    await goTo("Privacy");
    expect(screen.getByRole("checkbox", { name: copy.privacy.rules.regex })).toHaveAttribute("aria-checked", "false");
  });

  it("each first-run step announces Done or To do", async () => {
    await mountApp(bridge, {
      get_setup: () => setupState({ keyVerified: false, hasKey: false, extension: "missing", approvedCount: 0 }),
      get_openrouter: () => openRouterView({ hasKey: false, keyVerified: false }),
    });
    const list = screen.getByRole("list", { name: copy.live.setup.title });
    const key = within(list).getByTestId("step-key");
    expect(key).toHaveTextContent(copy.live.setup.todo);
    expect(key).toHaveAttribute("data-done", "false");
  });

  it("the feed is a role=list and a folded row carries its folded label", async () => {
    await mountApp(bridge, {
      get_status: recording,
      get_feed: () => ({ rows: [hiddenRow()], hasEarlier: false, cursor: null }),
    });
    const feed = screen.getByRole("region", { name: copy.feed.label });
    const list = within(feed).getByRole("list");
    const item = within(list).getByRole("listitem");
    expect(item).toHaveAccessibleName(
      copy.feed.foldedLabel.replace("{count}", "3").replace("{app}", copy.feed.hiddenApp),
    );
  });

  it("the evidence line is aria-live=polite", async () => {
    await mountApp(bridge, {
      get_status: recording,
      get_evidence: () => ({ kind: "captured", atMs: at(10, 42), app: "Zen", profile: null }),
    });
    const line = screen.getByText(`Last capture 10:42 · Zen`);
    expect(line.closest("[aria-live]")).toHaveAttribute("aria-live", "polite");
  });

  it("batch progress is aria-live=polite", async () => {
    await mountApp(bridge, {
      get_status: () => sessionView({ phase: "summarizing", sessionId: 1 }),
      summary_progress: () => ({ resolved: 3, total: 7 }),
    });
    const line = screen.getByText("Summarising · batch 3 of 7");
    expect(line.closest("[aria-live]")).toHaveAttribute("aria-live", "polite");
  });

  it("toasts live in a polite labelled region", async () => {
    await mountApp(bridge, { pick_window_to_hide: () => "Example Corp Notes" });
    await goTo("Privacy");
    fireEvent.click(screen.getByRole("button", { name: copy.privacy.hidden.choose }));
    await flush();
    await flush();
    const region = screen.getByRole("region", { name: copy.notices.regionLabel });
    expect(region).toHaveAttribute("aria-live", "polite");
    expect(region).toHaveTextContent("Example Corp Notes hidden");
  });
});

describe("focus ring", () => {
  const rich = (): Handlers => {
    const pairing = pairingState({
      pending: [profile({ id: 2, name: "Work" })],
      approved: [profile({ id: 3, name: "Client A" })],
      ignored: [profile({ id: 4, name: "Personal" })],
      connectedBrowsers: ["firefox"],
    });
    return {
      get_pairing_state: () => pairing,
      get_privacy: () =>
        privacyView({
          pairing,
          hiddenApps: [{ wmClass: "org.example.App", label: "Example Corp Notes" }],
          rules: [{ id: 1, pattern: "example.com", kind: "url", mode: "substring", projectId: 1, project: "Client A" }],
          neverInclude: ["Ignore payroll"],
        }),
      get_helper_status: () => helperStatus(["outdated", "missing"]),
    };
  };

  it("Live Workspace, first-run and idle: every control carries wl-focus", async () => {
    await mountApp(bridge, {
      ...rich(),
      get_setup: () =>
        setupState({
          keyVerified: false,
          extension: "missing",
          helper: null,
          browsers: [{ family: "firefox", manifestInstalled: false, hostConnected: false, requested: false }],
          approvedCount: 0,
        }),
      get_feed: () => ({ rows: [hiddenRow()], hasEarlier: true, cursor: { beforeMs: 1, beforeId: 1 } }),
      get_failed_batches: () => [{ batchId: 9, ordinal: 4, frames: 3 }],
      get_openrouter: () => openRouterView({ fallbackModels: ["example/fallback"] }),
      get_notices: () => ({ seq: 1, active: [note(1, "disk_full")] }),
    });
    expect(withoutRing()).toEqual([]);
  });

  it("Live Workspace, recording: every control carries wl-focus", async () => {
    await mountApp(bridge, { get_status: recording });
    expect(withoutRing()).toEqual([]);
  });

  it("Live Workspace, reviewing with the editor and Regenerate open: every control carries wl-focus", async () => {
    await mountApp(bridge, reviewing());
    expect(withoutRing()).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: copy.studio.edit }));
    await flush();
    expect(withoutRing()).toEqual([]);
    fireEvent.click(screen.getByRole("radio", { name: copy.studio.view.personal }));
    await flush();
    await flush();
    expect(withoutRing()).toEqual([]);
  });

  it("Privacy: every control carries wl-focus", async () => {
    await mountApp(bridge, rich());
    await goTo("Privacy");
    expect(withoutRing()).toEqual([]);
  });

  it("Costs: every control carries wl-focus", async () => {
    await mountApp(bridge);
    await goTo("Costs");
    expect(withoutRing()).toEqual([]);
  });

  it("Calendar: every control carries wl-focus", async () => {
    await mountApp(bridge, { get_calendar: () => calendarView() });
    await goTo("Calendar");
    expect(withoutRing()).toEqual([]);
  });

  it("Settings sheet: every control carries wl-focus", async () => {
    await mountApp(bridge, rich());
    await openSettings();
    expect(withoutRing(screen.getByRole("dialog"))).toEqual([]);
  });

  it("a notice modal's buttons carry wl-focus", async () => {
    await mountApp(bridge, { get_status: recording });
    act(() => bridge.emit("close-requested", "recording"));
    await flush();
    expect(withoutRing(screen.getByRole("dialog"))).toEqual([]);
  });
});

describe("tab order follows the information architecture", () => {
  const order = () =>
    [...document.querySelectorAll<HTMLElement>(TABBABLE)].filter(
      (el) => !el.hasAttribute("disabled") && el.getAttribute("tabindex") !== "-1",
    );
  const index = (el: HTMLElement) => order().indexOf(el);

  it("recording layout: session card, offline task, feed, then the studio rail", async () => {
    await mountApp(bridge, {
      get_feed: () => ({ rows: [hiddenRow({ count: 1, app: "Terminal", reason: "no_work_signal" })], hasEarlier: false, cursor: null }),
    });
    const main = screen.getByRole("main");
    const start = within(main).getAllByRole("button", { name: copy.live.session.start })[0]!;
    const task = within(main).getByLabelText(copy.live.offline.task);
    const chip = within(main).getByRole("button", { name: copy.feed.chips.no_work_signal });
    const rail = within(screen.getByRole("complementary", { name: copy.live.rail.label })).getByRole("button", {
      name: copy.live.rail.addTask,
    });
    const ranks = [start, task, chip, rail].map(index);
    expect(ranks.every((r) => r >= 0)).toBe(true);
    expect(ranks).toEqual([...ranks].sort((a, b) => a - b));
    // The header and navigation come before the page.
    expect(index(screen.getByRole("button", { name: copy.header.settings }))).toBeLessThan(index(start));
    expect(index(within(screen.getByRole("navigation", { name: copy.shell.navLabel })).getAllByRole("button")[0]!)).toBeLessThan(
      index(start),
    );
  });

  it("reviewing layout: the studio, then the session card, then the timeline strip", async () => {
    await mountApp(bridge, {
      ...reviewing(),
      get_feed: () => ({ rows: [hiddenRow({ count: 1, app: "Terminal" })], hasEarlier: false, cursor: null }),
    });
    const copyButton = screen.getByRole("button", { name: copy.studio.exportBar.copy });
    const start = screen.getAllByRole("button", { name: copy.live.session.start })[0]!;
    const strip = screen.getByRole("button", { name: /Day timeline/ });
    const ranks = [copyButton, start, strip].map(index);
    expect(ranks.every((r) => r >= 0)).toBe(true);
    expect(ranks).toEqual([...ranks].sort((a, b) => a - b));
  });
});
