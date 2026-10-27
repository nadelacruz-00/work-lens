import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost, useModal } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { settingsSections } from "../settings/registry";
import type { SettingsAnchor } from "../layout/nav";
import { SettingsSheet } from "./SettingsSheet";

vi.mock("../ipc/bridge");

function Harness({ start }: { start?: SettingsAnchor }) {
  const [state, setState] = useState<{ open: boolean; anchor: string | null; request: number }>({
    open: false,
    anchor: start ?? null,
    request: 0,
  });
  const { confirm } = useModal();
  return (
    <>
      <button onClick={() => setState({ open: true, anchor: start ?? null, request: 1 })}>Open sheet</button>
      <button onClick={() => setState((s) => ({ ...s, request: s.request + 1 }))}>Ask again</button>
      <button onClick={() => void confirm({ title: "Sure?", confirmLabel: "Yes", cancelLabel: "No" })}>Ask</button>
      <SettingsSheet
        open={state.open}
        anchor={state.anchor}
        request={state.request}
        onClose={() => setState({ open: false, anchor: null, request: 0 })}
      />
    </>
  );
}

let bridge: BridgeMock;
beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, writable: true, value: () => {} });
});
afterEach(() => {
  vi.restoreAllMocks();
  delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  bridge.reset();
});

const view = (ui: React.ReactElement) => render(<NoticeHost>{ui}</NoticeHost>);

describe("SettingsSheet", () => {
  it("renders nothing while closed", () => {
    view(<Harness />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("is a modal dialog with four sections in order, each with an id", () => {
    view(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const dialog = screen.getByRole("dialog", { name: "Settings" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    const headings = within(dialog).getAllByRole("heading", { level: 3 });
    expect(headings.map((h) => h.textContent)).toEqual(["OpenRouter", "Browser helper", "Capture", "Diagnostics"]);
    for (const anchor of ["openrouter", "browser-helper", "capture", "diagnostics"] as const) {
      const section = dialog.querySelector(`#settings-${anchor}`);
      expect(section).not.toBeNull();
      expect(section).toContainElement(screen.getByRole("heading", { name: settingsSections[anchor].title }));
    }
  });

  it("openSettings(\"capture\") focuses the Capture heading and scrolls it into view", () => {
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    view(<Harness start="capture" />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Capture" }));
    expect(scroll.mock.contexts).toEqual([document.getElementById("settings-capture")]);
  });

  it("asking for the same anchor again re-scrolls and re-focuses it", () => {
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    view(<Harness start="capture" />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    screen.getByRole("button", { name: "Close settings" }).focus();
    fireEvent.click(screen.getByRole("button", { name: "Ask again", hidden: true }));
    expect(scroll).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Capture" }));
  });

  it("without an anchor, focus lands on the Settings title", () => {
    view(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    expect(document.activeElement).toBe(screen.getByRole("heading", { level: 2, name: "Settings" }));
  });

  it("traps Tab inside the sheet", () => {
    view(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const close = screen.getByRole("button", { name: "Close settings" });
    close.focus();
    fireEvent.keyDown(close, { key: "Tab", shiftKey: true });
    expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement);
    // Focus outside the sheet is pulled back in on Tab.
    screen.getByRole("button", { name: "Open sheet", hidden: true }).focus();
    fireEvent.keyDown(document.body, { key: "Tab" });
    expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement);
  });

  /** Puts a second focusable in a section so the first and last tab stops differ. */
  function addFocusable() {
    const extra = document.createElement("button");
    extra.textContent = "Extra";
    document.getElementById("settings-capture")!.append(extra);
    return extra;
  }

  it("Shift+Tab from the title wraps to the last control, Tab from a section heading to the first", () => {
    view(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const extra = addFocusable();
    const close = screen.getByRole("button", { name: "Close settings" });
    const title = screen.getByRole("heading", { level: 2, name: "Settings" });
    title.focus();
    fireEvent.keyDown(title, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(extra);
    const h3 = screen.getByRole("heading", { name: "Diagnostics" });
    h3.focus();
    fireEvent.keyDown(h3, { key: "Tab" });
    expect(document.activeElement).toBe(close);
  });

  it("leaves Tab alone while a notice modal opened from the sheet has focus", async () => {
    view(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const close = screen.getByRole("button", { name: "Close settings" });
    const focusSpy = vi.spyOn(close, "focus");
    const ask = screen.getByRole("button", { name: "Ask" });
    ask.focus();
    fireEvent.click(ask);
    await act(async () => {});
    const no = screen.getByRole("button", { name: "No" });
    const yes = screen.getByRole("button", { name: "Yes" });
    expect(document.activeElement).toBe(no);
    focusSpy.mockClear();
    // Tab from the first control: nobody handles it (the browser moves focus).
    expect(fireEvent.keyDown(no, { key: "Tab" })).toBe(true);
    expect(focusSpy).not.toHaveBeenCalled();
    // The modal's own wrap still works from its last control.
    yes.focus();
    fireEvent.keyDown(yes, { key: "Tab" });
    expect(document.activeElement).toBe(no);
    expect(focusSpy).not.toHaveBeenCalled();
  });

  it("returns focus to the opener on close", async () => {
    view(<Harness start="capture" />);
    const opener = screen.getByRole("button", { name: "Open sheet" });
    opener.focus();
    fireEvent.click(opener);
    fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
    await act(async () => {});
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});
