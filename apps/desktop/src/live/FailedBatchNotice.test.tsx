import { act, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { FailedBatchNotice } from "./FailedBatchNotice";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const batch = { batchId: 4, ordinal: 2, frames: 3 };

function wrap(children: ReactNode) {
  return (
    <NavProvider>
      <NoticeHost>{children}</NoticeHost>
    </NavProvider>
  );
}

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("notice_action", () => undefined);
  bridge.handle("retry_batch", () => 1);
  bridge.handle("retry_batch_with_fallback", () => 1);
  bridge.handle("discard_batch", () => 3);
  bridge.handle("discard_spilled", () => 99);
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
});
afterEach(() => bridge.reset());

async function mount(fallbackModels: string[], onDone = vi.fn()) {
  render(wrap(<FailedBatchNotice batch={batch} fallbackModels={fallbackModels} onDone={onDone} />));
  await flush();
  return onDone;
}

describe("FailedBatchNotice", () => {
  it("failed batch notice offers fallback only when configured", async () => {
    await mount([]);
    expect(screen.getByText("Batch 2 couldn't be summarised")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Discard" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Use fallback model" })).toBeNull();
  });

  it("Retry and Use fallback model are scoped to their batch", async () => {
    const onDone = await mount(["example/model-b"]);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(bridge.calls).toContainEqual({ cmd: "retry_batch", args: { batchId: 4 } });
    fireEvent.click(screen.getByRole("button", { name: "Use fallback model" }));
    await flush();
    expect(bridge.calls).toContainEqual({ cmd: "retry_batch_with_fallback", args: { batchId: 4 } });
    // Never the global actions.
    expect(bridge.calls.some((c) => c.cmd === "notice_action" || c.cmd === "retry_with_fallback")).toBe(false);
    expect(onDone).toHaveBeenCalledTimes(2);
  });

  it("Discard asks first", async () => {
    const onDone = await mount([]);
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    await flush();
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent("Discard 3 waiting frames?");
    expect(dialog).toHaveTextContent("They can't be summarised or recovered after this.");
    expect(bridge.calls.some((c) => c.cmd === "discard_batch")).toBe(false);

    // Keep: nothing is discarded.
    fireEvent.click(screen.getByRole("button", { name: "Keep" }));
    await flush();
    expect(bridge.calls.some((c) => c.cmd === "discard_batch")).toBe(false);
    expect(onDone).not.toHaveBeenCalled();

    // Discard: confirmed.
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    await flush();
    const confirm = screen.getAllByRole("button", { name: "Discard" }).at(-1) as HTMLElement;
    fireEvent.click(confirm);
    await flush();
    expect(bridge.calls).toContainEqual({ cmd: "discard_batch", args: { batchId: 4 } });
    expect(bridge.calls.some((c) => c.cmd === "discard_spilled")).toBe(false);
    expect(onDone).toHaveBeenCalledTimes(1);
  });
});
