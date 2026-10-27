import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { OfflineTaskCard } from "./OfflineTaskCard";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

async function mount(onAdded?: () => void) {
  render(
    <NoticeHost>
      <OfflineTaskCard onAdded={onAdded} />
    </NoticeHost>,
  );
  await flush();
}
const fillIn = (task: string, minutes: string) => {
  fireEvent.change(screen.getByLabelText("Task"), { target: { value: task } });
  fireEvent.change(screen.getByLabelText("Minutes"), { target: { value: minutes } });
};
const add = async () => {
  fireEvent.click(screen.getByRole("button", { name: "Add task" }));
  await flush();
};

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("add_manual_task", () => 7);
});
afterEach(() => bridge.reset());

describe("OfflineTaskCard", () => {
  it('offline validation messages inline for "", 0, 1441 and 2.5', async () => {
    await mount();
    await add();
    expect(screen.getByText("Give the task a name")).toBeInTheDocument();
    for (const bad of ["", "0", "1441", "2.5"]) {
      fillIn("Standup", bad);
      await add();
      expect(screen.getByText("1 to 1,440 minutes"), bad).toBeInTheDocument();
      expect(screen.queryByText("Give the task a name")).toBeNull();
    }
    expect(bridge.calls.filter((c) => c.cmd === "add_manual_task")).toHaveLength(0);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("a core validation error shows inline", async () => {
    bridge.handle("add_manual_task", () => Promise.reject({ code: "validation", message: "1 to 1,440 minutes" }));
    await mount();
    fillIn("Standup", "15");
    await add();
    expect(screen.getByText("1 to 1,440 minutes")).toBeInTheDocument();
  });

  it("added task toasts and clears", async () => {
    await mount();
    fillIn("  Standup ", "15");
    await add();
    expect(bridge.calls.find((c) => c.cmd === "add_manual_task")).toEqual({
      cmd: "add_manual_task",
      args: { title: "Standup", minutes: 15 },
    });
    expect(screen.getByText("Task added")).toBeInTheDocument();
    expect(screen.getByLabelText("Task")).toHaveValue("");
    expect(screen.getByLabelText("Minutes")).toHaveValue("");
    expect(screen.getByLabelText("Task")).toHaveAttribute("maxlength", "200");
  });

  it("editing a field clears its own inline error only", async () => {
    await mount();
    await add();
    expect(screen.getByText("Give the task a name")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Minutes"), { target: { value: "5" } });
    expect(screen.getByText("Give the task a name")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Task"), { target: { value: "x" } });
    expect(screen.queryByText("Give the task a name")).toBeNull();
  });

  it("a core name error lands on the task field", async () => {
    bridge.handle("add_manual_task", () => Promise.reject({ code: "validation", message: "Give the task a name" }));
    await mount();
    fillIn("Standup", "15");
    await add();
    expect(screen.getByLabelText("Task")).toHaveAttribute("aria-invalid", "true");
  });

  it("calls onAdded after a successful add only", async () => {
    const onAdded = vi.fn();
    await mount(onAdded);
    await add();
    expect(onAdded).not.toHaveBeenCalled();
    fillIn("Standup", "15");
    await add();
    expect(onAdded).toHaveBeenCalledOnce();
  });
});
