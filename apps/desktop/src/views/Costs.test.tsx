import { act, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider, useNav } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { costsView } from "../test/costs-fixture";
import { mockWidth } from "../test/session-fixture";
import { Costs } from "./Costs";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const costCalls = () => bridge.calls.filter((c) => c.cmd === "get_costs");

beforeEach(() => {
  mockWidth(1400);
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_costs", () => costsView());
});
afterEach(() => bridge.reset());

function GoTo({ anchor }: { anchor: string }) {
  const nav = useNav();
  useEffect(() => nav.go("costs", anchor), [nav.go, anchor]);
  return null;
}

async function mount(anchor?: string) {
  const out = render(
    <NavProvider>
      <NoticeHost>
        {anchor ? <GoTo anchor={anchor} /> : null}
        <Costs />
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
  await flush();
  return out;
}

describe("Costs", () => {
  it("one h1 figure and no stat cards", async () => {
    const { container } = await mount();
    const h1s = container.querySelectorAll("h1");
    expect(h1s).toHaveLength(1);
    expect(h1s[0]).toHaveTextContent("$12.40 this month");
    expect(h1s[0]?.className).toContain("font-serif");
    expect(container.querySelector("[data-stat]")).toBeNull();
    expect(screen.getByRole("img", { name: /Spend per day/ })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Month" })).toHaveAttribute("aria-checked", "true");
  });

  it("context line and unknown-cost line, singular and plural", async () => {
    bridge.handle("get_costs", () => costsView({ monthCalls: 42, unknownCostCalls: 3 }));
    const first = await mount();
    expect(screen.getByText("of $15.00 · 128k tokens · 42 requests")).toBeInTheDocument();
    expect(screen.getByText("Cost unknown for 3 batches (no usage data returned)")).toBeInTheDocument();
    first.unmount();

    bridge.handle("get_costs", () => costsView({ monthCalls: 1, monthTokens: 950, unknownCostCalls: 1 }));
    await mount();
    expect(screen.getByText("of $15.00 · 950 tokens · 1 request")).toBeInTheDocument();
    expect(screen.getByText("Cost unknown for 1 batch (no usage data returned)")).toBeInTheDocument();
  });

  it("first-run state", async () => {
    bridge.handle("get_costs", () =>
      costsView({ monthUsd: 0, monthCalls: 0, monthTokens: 0, bars: [{ label: "1", usd: 0 }], rows: [] }),
    );
    const { container } = await mount();
    expect(container.querySelector("h1")).toHaveTextContent("$0.00 this month");
    expect(screen.getByText("of $15.00")).toBeInTheDocument();
    expect(screen.getByText("Costs appear after your first summary.")).toBeInTheDocument();
    expect(container.querySelectorAll("[data-bar]")).toHaveLength(1);
  });

  it("skeleton while loading", async () => {
    bridge.handle("get_costs", () => new Promise(() => {}));
    const { container } = await mount();
    expect(screen.getByTestId("costs-skeleton")).toBeInTheDocument();
    expect(container.querySelectorAll("[data-skeleton-bar]").length).toBeGreaterThan(3);
    expect(container.innerHTML).not.toContain("animate-");
    expect(container.querySelectorAll("h1")).toHaveLength(1);
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("range switch calls get_costs", async () => {
    await mount();
    expect(costCalls().at(-1)?.args).toEqual({ range: "month" });
    fireEvent.click(screen.getByRole("radio", { name: "Week" }));
    await flush();
    expect(costCalls().at(-1)?.args).toEqual({ range: "week" });
    fireEvent.click(screen.getByRole("radio", { name: "Year" }));
    await flush();
    expect(costCalls().at(-1)?.args).toEqual({ range: "year" });
    expect(screen.getByRole("radio", { name: "Year" })).toHaveAttribute("aria-checked", "true");
  });

  it("the table shows date, time, kind, requests and cost", async () => {
    await mount();
    const table = screen.getByRole("table");
    expect(table).toHaveTextContent("Summary");
    expect(table).toHaveTextContent("Recording");
    expect(table).toHaveTextContent("24 Oct");
    expect(table).toHaveTextContent("09:00");
    expect(table).toHaveTextContent("$1.50");
    expect(table).toHaveTextContent("unknown");
  });

  it("cap editor validates and toasts", async () => {
    bridge.handle("set_spend_cap", () => costsView({ capUsd: 25 }));
    await mount();
    const field = screen.getByLabelText("Monthly spending cap");
    expect(field).toHaveValue("15.00");
    for (const bad of ["0", "0.00", "10000.01", "20000"]) {
      fireEvent.change(field, { target: { value: bad } });
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await flush();
      expect(screen.getByText("Enter an amount from $0.01 to $10,000")).toBeInTheDocument();
    }
    fireEvent.change(field, { target: { value: "abc" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "set_spend_cap")).toHaveLength(0);

    fireEvent.change(field, { target: { value: "25" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "set_spend_cap")[0]?.args).toEqual({ usd: 25 });
    expect(screen.getByText("Spending cap saved")).toBeInTheDocument();
  });

  it("the server's validation message shows inline", async () => {
    bridge.handle("set_spend_cap", () => Promise.reject({ code: "validation", message: "Server says no" }));
    await mount();
    fireEvent.change(screen.getByLabelText("Monthly spending cap"), { target: { value: "20" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await flush();
    expect(screen.getByText("Server says no")).toBeInTheDocument();
  });

  it("Raise cap anchor focuses the field", async () => {
    await mount("costs-cap");
    expect(document.activeElement).toBe(screen.getByLabelText("Monthly spending cap"));
  });

  it("a repeated Raise cap focuses the field again", async () => {
    function RaiseCap() {
      const nav = useNav();
      return (
        <button type="button" onClick={() => nav.go("costs", "costs-cap")}>
          raise
        </button>
      );
    }
    render(
      <NavProvider>
        <NoticeHost>
          <RaiseCap />
          <Costs />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    await flush();
    const field = screen.getByLabelText("Monthly spending cap");
    const raise = screen.getByRole("button", { name: "raise" });
    fireEvent.click(raise);
    await flush();
    expect(document.activeElement).toBe(field);
    raise.focus();
    expect(document.activeElement).not.toBe(field);
    fireEvent.click(raise);
    await flush();
    expect(document.activeElement).toBe(field);
  });

  it("a summary event reloads the figures", async () => {
    await mount();
    const before = costCalls().length;
    act(() => bridge.emit("summary", { source: "stop", outcome: "drafted", draftId: 1, error: null }));
    await flush();
    expect(costCalls().length).toBe(before + 1);
  });

  it("the quiet link opens OpenRouter credits", async () => {
    bridge.handle("open_link", () => undefined);
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Open OpenRouter" }));
    await flush();
    expect(bridge.calls.find((c) => c.cmd === "open_link")?.args).toEqual({ id: "openrouter_credits" });
  });
});
