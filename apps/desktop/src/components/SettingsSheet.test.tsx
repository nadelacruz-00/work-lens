import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { settingsSections } from "../settings/registry";
import type { SettingsAnchor } from "../layout/nav";
import { SettingsSheet } from "./SettingsSheet";

function Harness({ start }: { start?: SettingsAnchor }) {
  const [state, setState] = useState<{ open: boolean; anchor: string | null }>({ open: false, anchor: start ?? null });
  return (
    <>
      <button onClick={() => setState({ open: true, anchor: start ?? null })}>Open sheet</button>
      <SettingsSheet open={state.open} anchor={state.anchor} onClose={() => setState({ open: false, anchor: null })} />
    </>
  );
}

describe("SettingsSheet", () => {
  it("renders nothing while closed", () => {
    render(<Harness />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("is a modal dialog with four sections in order, each with an id", () => {
    render(<Harness />);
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
    const scroll = (Element.prototype.scrollIntoView = (() => {}) as never);
    let scrolled: Element | null = null;
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled = this;
    };
    render(<Harness start="capture" />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const heading = screen.getByRole("heading", { name: "Capture" });
    expect(document.activeElement).toBe(heading);
    expect(scrolled).toBe(document.getElementById("settings-capture"));
    Element.prototype.scrollIntoView = scroll;
  });

  it("without an anchor, focus lands on the Settings title", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    expect(document.activeElement).toBe(screen.getByRole("heading", { level: 2, name: "Settings" }));
  });

  it("traps Tab inside the sheet", () => {
    render(<Harness />);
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

  it("returns focus to the opener on close", async () => {
    render(<Harness start="capture" />);
    const opener = screen.getByRole("button", { name: "Open sheet" });
    opener.focus();
    fireEvent.click(opener);
    fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
    await act(async () => {});
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});
