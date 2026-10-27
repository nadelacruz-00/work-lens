import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { NeverInclude } from "./NeverInclude";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

describe("NeverInclude", () => {
  it("never include saves lines", async () => {
    bridge.handle("set_never_include", (a: { lines: string[] }) =>
      a.lines.map((l) => l.trim()).filter((l) => l !== ""),
    );
    render(
      <NoticeHost>
        <NeverInclude lines={["Example Corp salaries"]} />
      </NoticeHost>,
    );
    await flush();
    const box = screen.getByLabelText("Instructions, one per line");
    expect(box.tagName).toBe("TEXTAREA");
    expect(box).toHaveValue("Example Corp salaries");
    const help = screen.getByText("WorkLens tells the model never to include these in a report.");
    expect(box.getAttribute("aria-describedby")).toContain(help.id);

    fireEvent.change(box, { target: { value: "Example Corp salaries\n\n  Client A codename  " } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await flush();
    expect(calls("set_never_include")).toEqual([
      { cmd: "set_never_include", args: { lines: ["Example Corp salaries", "", "  Client A codename  "] } },
    ]);
    expect(screen.getByText("Saved")).toBeInTheDocument();
    expect(box).toHaveValue("Example Corp salaries\nClient A codename");
  });

  it("shows core's bound inline", async () => {
    bridge.handle("set_never_include", () => {
      throw { code: "validation", message: "50 lines at most" };
    });
    render(
      <NoticeHost>
        <NeverInclude lines={[]} />
      </NoticeHost>,
    );
    await flush();
    fireEvent.change(screen.getByLabelText("Instructions, one per line"), { target: { value: "a" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await flush();
    const err = screen.getByText("50 lines at most");
    expect(screen.getByLabelText("Instructions, one per line").getAttribute("aria-describedby")).toContain(err.id);
    expect(screen.queryByText("Saved")).toBeNull();
  });
});
