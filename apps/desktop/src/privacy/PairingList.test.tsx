import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PairingState } from "../ipc/types";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { pairingState, profile } from "../test/privacy-fixture";
import { PairingList } from "./PairingList";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

async function mount(pairing: PairingState, onPairing = vi.fn()) {
  render(
    <NoticeHost>
      <PairingList pairing={pairing} onPairing={onPairing} />
    </NoticeHost>,
  );
  await flush();
  return onPairing;
}

describe("PairingList", () => {
  it("shows the empty copy", async () => {
    await mount(pairingState());
    expect(
      screen.getByText("Name your work profile in the browser extension and it will appear here."),
    ).toBeInTheDocument();
  });

  it("a pending row: browser, profile, first seen, Approve and Ignore", async () => {
    await mount(pairingState({ pending: [profile()] }));
    const row = screen.getByRole("listitem");
    expect(within(row).getByText("firefox")).toBeInTheDocument();
    expect(within(row).getByText("Work")).toBeInTheDocument();
    const seen = within(row).getByText("24 Oct 10:42");
    expect(seen.className).toContain("font-mono");
    expect(within(row).getByRole("button", { name: "Approve Work" })).toBeEnabled();
    expect(within(row).getByRole("button", { name: "Ignore Work" })).toBeEnabled();
  });

  it("pairing row shows supersede warning before Approve", async () => {
    const old = profile({ id: 1, name: "Work" });
    const fresh = profile({ id: 2, name: "Work", supersedes: 1 });
    await mount(pairingState({ approved: [old], pending: [fresh] }));
    const asking = screen.getByRole("list", { name: "Profiles asking to pair" });
    const warning = within(asking).getByText("Approving replaces the existing “Work” profile of firefox");
    // Shown before anything is clicked, and read with the Approve button.
    const approve = within(asking).getByRole("button", { name: "Approve Work" });
    expect(approve.getAttribute("aria-describedby")).toContain(warning.id);
    expect(calls("approve_profile")).toEqual([]);
  });

  it("unsupported row disables Approve with the copy", async () => {
    await mount(pairingState({ pending: [profile({ browser: "midori", supported: false })] }));
    const why = screen.getByText("midori isn't supported yet, so this profile can't be approved.");
    const approve = screen.getByRole("button", { name: "Approve Work" });
    expect(approve).toBeDisabled();
    expect(approve.getAttribute("aria-describedby")).toContain(why.id);
    expect(screen.getByRole("button", { name: "Ignore Work" })).toBeEnabled();
  });

  it("approve toasts the profile", async () => {
    const after = pairingState({ version: 2, approved: [profile()] });
    bridge.handle("approve_profile", () => after);
    const onPairing = await mount(pairingState({ pending: [profile()] }));
    fireEvent.click(screen.getByRole("button", { name: "Approve Work" }));
    await flush();
    expect(calls("approve_profile")).toEqual([{ cmd: "approve_profile", args: { id: 1 } }]);
    expect(screen.getByText("Work approved")).toBeInTheDocument();
    expect(onPairing).toHaveBeenCalledWith(after);
  });

  it("Ignore hands back the new lists", async () => {
    const after = pairingState({ version: 2, ignored: [profile()] });
    bridge.handle("ignore_profile", () => after);
    const onPairing = await mount(pairingState({ pending: [profile()] }));
    fireEvent.click(screen.getByRole("button", { name: "Ignore Work" }));
    await flush();
    expect(calls("ignore_profile")).toEqual([{ cmd: "ignore_profile", args: { id: 1 } }]);
    expect(onPairing).toHaveBeenCalledWith(after);
  });

  it("ignored profiles are a collapsed list with Approve", async () => {
    bridge.handle("approve_profile", () => pairingState({ version: 2 }));
    await mount(pairingState({ ignored: [profile({ id: 4, name: "Personal" })] }));
    const toggle = screen.getByRole("button", { name: "Ignored (1)" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: "Approve Personal" })).toBeNull();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByRole("button", { name: "Approve Personal" }));
    await flush();
    expect(calls("approve_profile")).toEqual([{ cmd: "approve_profile", args: { id: 4 } }]);
  });

  it("approved rows: sage dot, read-only rename note", async () => {
    await mount(pairingState({ approved: [profile()] }));
    const paired = screen.getByRole("list", { name: "Paired profiles" });
    const rename = within(paired).getByText("Rename in the extension");
    expect(rename).toHaveAttribute("title", "Renaming in the extension asks to pair again under the new name");
    expect(rename.tagName).not.toBe("BUTTON");
    expect(paired.querySelector(".bg-sage")).not.toBeNull();
  });

  it("Revoke asks with the consequence sentence", async () => {
    bridge.handle("revoke_profile", () => pairingState({ version: 2 }));
    await mount(pairingState({ approved: [profile()] }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke Work" }));
    await flush();
    const dialog = screen.getByRole("dialog", { name: "Revoke Work?" });
    expect(
      within(dialog).getByText(
        "To pair this profile again, open the WorkLens extension's options and choose Reset pairing",
      ),
    ).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await flush();
    expect(calls("revoke_profile")).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "Revoke Work" }));
    await flush();
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Revoke" }));
    await flush();
    expect(calls("revoke_profile")).toEqual([{ cmd: "revoke_profile", args: { id: 1 } }]);
  });

  it("pairing rows ellipsise long names", async () => {
    const hostile = `<script>alert(1)</script> עברית 😀\nsecond line ${"x".repeat(1024)}`;
    await mount(pairingState({ pending: [profile({ name: hostile, browser: `<b>${"y".repeat(300)}</b>` })] }));
    const row = screen.getByRole("listitem");
    expect(document.querySelector("script")).toBeNull();
    expect(row.querySelector("b")).toBeNull();
    const name = within(row).getByText((_, el) => el?.textContent === hostile && el.tagName === "SPAN");
    expect(name.className).toContain("truncate");
    expect(name.className).toContain("min-w-0");
    expect(name).toHaveAttribute("title", hostile);
    const browser = within(row).getByText(`<b>${"y".repeat(300)}</b>`);
    expect(browser.className).toContain("truncate");
    // The row lays out on one line and lets its text shrink.
    expect(row.className).toContain("min-w-0");
  });
});
