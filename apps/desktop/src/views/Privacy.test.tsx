import { act, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider, useNav } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { helperStatus, pairingState, privacyView, profile } from "../test/privacy-fixture";
import { mockWidth } from "../test/session-fixture";
import { Privacy } from "./Privacy";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

beforeEach(() => {
  mockWidth(1400);
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_privacy", () => privacyView());
  bridge.handle("get_helper_status", () => helperStatus());
  bridge.handle("get_pairing_state", () => pairingState({ connectedBrowsers: ["firefox"] }));
});
afterEach(() => bridge.reset());

function GoTo({ anchor }: { anchor: string }) {
  const nav = useNav();
  useEffect(() => nav.go("privacy", anchor), [nav.go, anchor]);
  return null;
}

async function mount(anchor?: string) {
  const out = render(
    <NavProvider>
      <NoticeHost>
        {anchor ? <GoTo anchor={anchor} /> : null}
        <Privacy />
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
  await flush();
  return out;
}

describe("Privacy", () => {
  it("sections render in order with their anchors", async () => {
    const { container } = await mount();
    const ids = [...container.querySelectorAll("[id^='privacy-']")].map((el) => el.id);
    expect(ids).toEqual([
      "privacy-helper",
      "privacy-profiles",
      "privacy-hidden-apps",
      "privacy-rules",
      "privacy-never-include",
    ]);
    expect(screen.getByRole("heading", { name: "Hidden apps" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Project rules" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Never include" })).toBeInTheDocument();
    expect(screen.getByText("Helper connected · firefox")).toBeInTheDocument();
  });

  it("scrolls to the anchor it was opened at", async () => {
    const scrolled: string[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this.id);
    };
    await mount("privacy-hidden-apps");
    expect(scrolled).toContain("privacy-hidden-apps");
  });

  it("a newer pairing event replaces the loaded lists", async () => {
    await mount();
    expect(screen.queryByText("Work")).toBeNull();
    act(() => bridge.emit("pairing", pairingState({ version: 5, pending: [profile()], connectedBrowsers: ["firefox"] })));
    await flush();
    expect(screen.getByText("Work")).toBeInTheDocument();
  });

  it("a slow helper status never holds the other sections, and reloads don't re-run it", async () => {
    let answer: (v: unknown) => void = () => {};
    bridge.handle("get_helper_status", () => new Promise((r) => (answer = r)));
    bridge.handle("pick_window_to_hide", () => "Code");
    await mount();
    expect(screen.getByText("Checking the browser helper\u2026")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Hidden apps" })).toBeInTheDocument();
    act(() => screen.getByRole("button", { name: "Choose window to hide" }).click());
    await flush();
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "get_privacy")).toHaveLength(2);
    expect(bridge.calls.filter((c) => c.cmd === "get_helper_status")).toHaveLength(1);
    await act(async () => answer(helperStatus()));
    expect(screen.getByText("Helper connected \u00b7 firefox")).toBeInTheDocument();
  });
});
