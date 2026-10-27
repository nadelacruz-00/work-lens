import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dayMonthTime, dayString } from "../format";
import { pickZipPath } from "../ipc/bridge";
import type { DiagnosticsView } from "../ipc/types";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { Diagnostics } from "./Diagnostics";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

const view = (over: Partial<DiagnosticsView> = {}): DiagnosticsView => ({
  appVersion: "0.1.0",
  counters: {
    frames_captured: 12,
    frames_skipped: 3,
    frames_deduped: 4,
    frames_spilled: 0,
    frames_purged: 1,
    batches_ok: 2,
    batches_failed: 1,
    batches_permanent: 0,
    gate_allowed: 7,
    gate_denied: 2,
    gate_timeout: 1,
    helper_connects: 1,
    extension_relinks: 2,
    keystore_pauses: 0,
  },
  errors: [
    { ts: "2026-10-27T09:15:00.000Z", code: "batch_failed", message: "batch upload failed", error: "timeout" },
  ],
  components: {
    extension: "connected",
    extensionInterface: 2,
    extensionFound: null,
    helper: "connected",
    helperBrowsers: ["firefox"],
    keystore: "ok",
    disk: "ok",
    schema: 3,
  },
  ...over,
});

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  vi.mocked(pickZipPath).mockReset();
});
afterEach(() => bridge.reset());

const mount = async () => {
  render(
    <NoticeHost>
      <Diagnostics />
    </NoticeHost>,
  );
  await flush();
};

describe("Diagnostics settings", () => {
  it("lists the counters, the last errors and the component status", async () => {
    bridge.handle("get_diagnostics", () => view());
    await mount();
    const counters = screen.getByRole("list", { name: "Counters" });
    expect(within(counters).getAllByRole("listitem")).toHaveLength(14);
    expect(within(counters).getByText("frames captured")).toBeInTheDocument();
    expect(within(counters).getByText("extension relinks")).toBeInTheDocument();
    expect(counters.className).toContain("font-mono");
    const errors = screen.getByRole("list", { name: "Last errors" });
    const time = dayMonthTime(Date.parse("2026-10-27T09:15:00.000Z"));
    expect(within(errors).getByText(`batch_failed · ${time} · batch upload failed`)).toBeInTheDocument();
    const status = screen.getByRole("list", { name: "Components" });
    expect(within(status).getByText("GNOME extension: connected (interface 2)")).toBeInTheDocument();
    expect(within(status).getByText("Browser helper: connected (firefox)")).toBeInTheDocument();
    expect(within(status).getByText("Keystore: unlocked")).toBeInTheDocument();
    expect(within(status).getByText("Disk: space available")).toBeInTheDocument();
    expect(within(status).getByText("Database: schema 3")).toBeInTheDocument();
  });

  it("says when there are no errors and words a degraded status", async () => {
    bridge.handle("get_diagnostics", () =>
      view({
        errors: [],
        components: {
          extension: "too_old",
          extensionInterface: 2,
          extensionFound: 1,
          helper: "no_listener",
          helperBrowsers: [],
          keystore: "locked",
          disk: "full",
          schema: 3,
        },
      }),
    );
    await mount();
    expect(screen.getByText("No errors since WorkLens started.")).toBeInTheDocument();
    expect(screen.getByText("GNOME extension: too old (interface 1, needs 2)")).toBeInTheDocument();
    expect(screen.getByText("Browser helper: browser listener off")).toBeInTheDocument();
    expect(screen.getByText("Keystore: locked")).toBeInTheDocument();
    expect(screen.getByText("Disk: full")).toBeInTheDocument();
  });

  it("offers a retry when the read fails", async () => {
    let fail = true;
    bridge.handle("get_diagnostics", () => {
      if (fail) throw { code: "internal", message: "x" };
      return view();
    });
    await mount();
    expect(screen.getByText("Couldn't read the diagnostics.")).toBeInTheDocument();
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(screen.getByRole("list", { name: "Counters" })).toBeInTheDocument();
  });

  it("exports the bundle where the save dialog chose and toasts", async () => {
    bridge.handle("get_diagnostics", () => view());
    bridge.handle("export_diagnostics", () => null);
    vi.mocked(pickZipPath).mockResolvedValueOnce(null).mockResolvedValueOnce("/home/user/d.zip");
    await mount();
    const button = screen.getByRole("button", { name: "Export diagnostics bundle" });
    expect(button.className).toContain("wl-focus");
    fireEvent.click(button);
    await flush();
    expect(pickZipPath).toHaveBeenCalledWith(`worklens-diagnostics-${dayString(new Date())}.zip`, "Zip archive");
    expect(bridge.calls.filter((c) => c.cmd === "export_diagnostics")).toHaveLength(0);
    fireEvent.click(button);
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "export_diagnostics")).toEqual([
      { cmd: "export_diagnostics", args: { path: "/home/user/d.zip" } },
    ]);
    expect(screen.getByText("Diagnostics bundle saved")).toBeInTheDocument();
  });

  it("toasts core's reason when it refuses the path", async () => {
    bridge.handle("get_diagnostics", () => view());
    bridge.handle("export_diagnostics", () => {
      throw { code: "validation", message: "Save the bundle as a .zip file" };
    });
    vi.mocked(pickZipPath).mockResolvedValueOnce("/home/user/d.txt");
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Export diagnostics bundle" }));
    await flush();
    expect(screen.getByText("Save the bundle as a .zip file")).toBeInTheDocument();
    expect(screen.queryByText("Diagnostics bundle saved")).toBeNull();
  });
});
