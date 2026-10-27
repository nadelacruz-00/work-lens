import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { call, subscribe } from "../ipc/bridge";
import type { ConditionId, NoticeChange, NoticePayload } from "../ipc/types";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { NoticeHost, useCommand, useModal, useToast } from "./NoticeHost";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const none: NoticePayload = { kind: "none" };
const change = (seq: number, id: ConditionId, payload: NoticePayload = none, active = true): NoticeChange => ({
  seq,
  id,
  active,
  payload,
});
const snapshotOf = (...active: NoticeChange[]) => ({ seq: Math.max(0, ...active.map((a) => a.seq)), active });

/** Flushes the subscribe-then-snapshot promises. */
const flush = () => act(async () => {});

function show(active: NoticeChange[], props: Partial<Parameters<typeof NoticeHost>[0]> = {}) {
  bridge.handle("get_notices", () => snapshotOf(...active));
  render(<NoticeHost {...props}>{null}</NoticeHost>);
  return flush();
}

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("notice_action", () => undefined);
  bridge.handle("dismiss_notice", () => undefined);
  bridge.handle("open_link", () => undefined);
});
afterEach(() => {
  vi.useRealTimers();
  bridge.reset();
});

describe("NoticeHost", () => {
  it("listens to notice and toast before it calls get_notices", async () => {
    await show([]);
    const events = vi.mocked(subscribe).mock.calls.map((c) => c[0]);
    expect(events).toEqual(expect.arrayContaining(["notice", "toast"]));
    const getIdx = vi.mocked(call).mock.calls.findIndex((c) => c[0] === "get_notices");
    expect(getIdx).toBeGreaterThanOrEqual(0);
    const getOrder = vi.mocked(call).mock.invocationCallOrder[getIdx]!;
    for (const order of vi.mocked(subscribe).mock.invocationCallOrder) expect(order).toBeLessThan(getOrder);
  });

  it("the bar shows the top condition with its copy, role and action", async () => {
    await show([change(1, "frames_waiting", { kind: "framesWaiting", count: 2 }), change(2, "disk_full")]);
    const bar = screen.getByRole("status");
    expect(bar).toHaveAttribute("aria-live", "polite");
    expect(bar).toHaveTextContent("Disk full; capture paused");
    expect(bar.querySelectorAll("button")).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
    // An event clearing it brings the next one up.
    act(() => bridge.emit("notice", change(3, "disk_full", none, false)));
    expect(bar).toHaveTextContent("2 frames waiting encrypted");
  });

  it("a clear event that lands before a stale snapshot is not undone", async () => {
    let release!: () => void;
    bridge.handle("get_notices", () => new Promise((r) => (release = () => r(snapshotOf(change(3, "keystore_locked"))))));
    render(<NoticeHost>{null}</NoticeHost>);
    await flush();
    act(() => bridge.emit("notice", change(7, "keystore_locked", none, false)));
    release();
    await flush();
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
  });

  it("the bar has no action for a condition without one", async () => {
    await show([change(1, "capture_cap")]);
    expect(screen.getByRole("status")).toHaveTextContent("Capture cap reached");
    expect(screen.queryByRole("button")).toBeNull();
  });

  describe("action dispatch", () => {
    const argsOf = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd).map((c) => c.args);

    it("notice_action passes the condition id", async () => {
      await show([change(1, "keystore_locked")]);
      fireEvent.click(screen.getByRole("button", { name: "Retry" }));
      await flush();
      expect(argsOf("notice_action")).toEqual([{ id: "keystore_locked" }]);
    });
    it("dismiss passes the condition id", async () => {
      await show([change(1, "frames_lost", { kind: "framesLost", from: "09:00", to: "09:30", cause: "crash" })]);
      fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
      await flush();
      expect(argsOf("dismiss_notice")).toEqual([{ id: "frames_lost" }]);
    });
    it("open_link names the link id", async () => {
      await show([change(1, "credits_exhausted")]);
      fireEvent.click(screen.getByRole("button", { name: "Open OpenRouter" }));
      await flush();
      expect(argsOf("open_link")).toEqual([{ id: "openrouter_credits" }]);
    });
    it("open_settings hands the section to the shell", async () => {
      const onOpenSettings = vi.fn();
      await show([change(1, "api_key", { kind: "apiKey", state: "rejected" })], { onOpenSettings });
      fireEvent.click(screen.getByRole("button", { name: "Open Settings" }));
      expect(onOpenSettings).toHaveBeenCalledWith("openrouter");
    });
    it("go_costs hands over to the shell", async () => {
      const onGoCosts = vi.fn();
      await show([change(1, "spending_cap")], { onGoCosts });
      fireEvent.click(screen.getByRole("button", { name: "Raise cap" }));
      expect(onGoCosts).toHaveBeenCalledOnce();
    });
    it("a rejected action never escapes as an unhandled rejection", async () => {
      bridge.handle("dismiss_notice", () => Promise.reject({ code: "validation", message: "Check this value." }));
      await show([change(1, "frames_lost", { kind: "framesLost", from: "09:00", to: "09:30", cause: "crash" })]);
      const proc = (globalThis as unknown as { process: { on(e: string, f: (x: unknown) => void): void; off(e: string, f: (x: unknown) => void): void } }).process;
      const seen: unknown[] = [];
      const on = (e: unknown) => seen.push(e);
      proc.on("unhandledRejection", on);
      fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
      await flush();
      await new Promise((r) => setTimeout(r, 10));
      proc.off("unhandledRejection", on);
      expect(seen).toEqual([]);
    });

    it("a failing action toasts the message and code", async () => {
      bridge.handle("notice_action", () => Promise.reject({ code: "platform", message: "The desktop didn't answer. Try again." }));
      await show([change(1, "disk_full")]);
      fireEvent.click(screen.getByRole("button", { name: "Retry" }));
      await flush();
      expect(screen.getByText("The desktop didn't answer. Try again. (platform)")).toBeInTheDocument();
    });
  });

  describe("startup failures", () => {
    it("retries the snapshot with backoff and then shows it", async () => {
      vi.useFakeTimers();
      let n = 0;
      bridge.handle("get_notices", () => {
        if (++n < 3) return Promise.reject({ code: "platform", message: "x" });
        return snapshotOf(change(1, "disk_full"));
      });
      render(<NoticeHost>{null}</NoticeHost>);
      await flush();
      expect(screen.getByRole("status")).toBeEmptyDOMElement();
      await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
      expect(n).toBe(3);
      expect(screen.getByRole("status")).toHaveTextContent("Disk full; capture paused");
    });

    it("toasts the catch-all copy after the last attempt fails", async () => {
      vi.useFakeTimers();
      let n = 0;
      bridge.handle("get_notices", () => {
        n++;
        return Promise.reject({ code: "platform", message: "secret title" });
      });
      render(<NoticeHost>{null}</NoticeHost>);
      await flush();
      await act(async () => void (await vi.advanceTimersByTimeAsync(1000)));
      expect(n).toBe(3);
      expect(screen.getByText("The desktop didn't answer. Try again. (platform)")).toBeInTheDocument();
      expect(screen.queryByText(/secret title/)).toBeNull();
    });

    it("retries a failed subscribe too", async () => {
      vi.useFakeTimers();
      vi.mocked(subscribe).mockRejectedValueOnce(new Error("no bus"));
      bridge.handle("get_notices", () => snapshotOf(change(1, "capture_cap")));
      render(<NoticeHost>{null}</NoticeHost>);
      await flush();
      await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
      expect(screen.getByRole("status")).toHaveTextContent("Capture cap reached");
      expect(vi.mocked(subscribe).mock.calls.map((c) => c[0])).toContain("toast");
    });

    it("unsubscribes a listener that resolves after unmount", async () => {
      const unlisten = vi.fn();
      let resolve!: (u: () => void) => void;
      vi.mocked(subscribe).mockImplementationOnce(() => new Promise((r) => (resolve = r)));
      bridge.handle("get_notices", () => snapshotOf());
      const { unmount } = render(<NoticeHost>{null}</NoticeHost>);
      await flush();
      unmount();
      resolve(unlisten);
      await flush();
      expect(unlisten).toHaveBeenCalled();
      expect(vi.mocked(subscribe).mock.calls.map((c) => c[0])).toEqual(["notice"]);
    });
  });

  describe("toasts", () => {
    it("a toast event shows and disappears after 4 s", async () => {
      vi.useFakeTimers();
      await show([]);
      act(() => bridge.emit("toast", "Copied to clipboard"));
      const toast = screen.getByText("Copied to clipboard");
      expect(toast).toHaveClass("wl-toast-in");
      act(() => void vi.advanceTimersByTime(3999));
      expect(screen.getByText("Copied to clipboard")).toBeInTheDocument();
      act(() => void vi.advanceTimersByTime(1));
      expect(screen.queryByText("Copied to clipboard")).toBeNull();
    });

    it("stacks at most two and announces politely", async () => {
      bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
      const { result } = renderHook(() => useToast(), { wrapper: Wrapper });
      await flush();
      act(() => {
        result.current.push("one");
        result.current.push("two");
        result.current.push("three");
      });
      expect(screen.queryByText("one")).toBeNull();
      expect(screen.getByText("two")).toBeInTheDocument();
      expect(screen.getByText("three")).toBeInTheDocument();
      expect(screen.getByRole("region", { name: "Notifications" })).toHaveAttribute("aria-live", "polite");
    });
  });
});

function Wrapper({ children }: { children: ReactNode }) {
  return <NoticeHost>{children}</NoticeHost>;
}

describe("useCommand", () => {
  beforeEach(() => bridge.handle("get_notices", () => ({ seq: 0, active: [] })));

  it("uses copy for the code and a generic line for anything else", async () => {
    const { result } = renderHook(() => useCommand(), { wrapper: Wrapper });
    await flush();
    await act(async () => {
      await result.current(Promise.reject({ code: "io", message: "/home/me/secret.db: denied" }));
    });
    expect(screen.getByText("Couldn't read or write a file. (io)")).toBeInTheDocument();
    await act(async () => {
      await result.current(Promise.reject(new Error("raw /private/path failure")));
    });
    expect(screen.getByText("Something went wrong. Try again. (internal)")).toBeInTheDocument();
    expect(screen.queryByText(/private/)).toBeNull();
  });

  it("useCommand toasts message and code, ignores invalid_transition, rethrows validation", async () => {
    const { result } = renderHook(() => useCommand(), { wrapper: Wrapper });
    await flush();
    await expect(result.current(Promise.resolve(5))).resolves.toBe(5);

    await act(async () => {
      await expect(result.current(Promise.reject({ code: "store", message: "WorkLens couldn't save that." }))).resolves.toBeUndefined();
    });
    expect(screen.getByText("WorkLens couldn't save that. (store)")).toBeInTheDocument();

    await act(async () => {
      await result.current(Promise.reject({ code: "invalid_transition", message: "That can't be done right now." }));
    });
    expect(screen.queryByText(/invalid_transition/)).toBeNull();

    const err = { code: "validation", message: "Check this value." };
    await act(async () => {
      await expect(result.current(Promise.reject(err))).rejects.toBe(err);
    });
    expect(screen.queryByText(/validation/)).toBeNull();
  });
});

describe("modal", () => {
  function Opener({ onResult, label = "Open", title = "Discard 3 waiting frames?" }: { onResult: (v: boolean) => void; label?: string; title?: string }) {
    const { confirm } = useModal();
    return (
      <button
        onClick={() =>
          void confirm({ title, body: "They cannot be recovered.", confirmLabel: "Discard", cancelLabel: "Keep", tone: "coral" }).then(onResult)
        }
      >
        {label}
      </button>
    );
  }
  async function open(onResult: (v: boolean) => void) {
    bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
    render(
      <NoticeHost>
        <Opener onResult={onResult} />
        <a href="#x">outside</a>
      </NoticeHost>,
    );
    await flush();
    const opener = screen.getByRole("button", { name: "Open" });
    opener.focus();
    fireEvent.click(opener);
    await flush();
    return opener;
  }

  it("is a labelled, modal dialog", async () => {
    await open(() => {});
    const dialog = screen.getByRole("dialog", { name: "Discard 3 waiting frames?" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveTextContent("They cannot be recovered.");
  });

  it("traps Tab inside the dialog", async () => {
    await open(() => {});
    const dialog = screen.getByRole("dialog");
    const keep = screen.getByRole("button", { name: "Keep" });
    const discard = screen.getByRole("button", { name: "Discard" });
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
    // Tab from the last control wraps to the first; Shift+Tab from the first wraps to the last.
    discard.focus();
    fireEvent.keyDown(discard, { key: "Tab" });
    expect(document.activeElement).toBe(keep);
    fireEvent.keyDown(keep, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(discard);
  });

  it("Esc resolves false and returns focus to the opener", async () => {
    const onResult = vi.fn();
    const opener = await open(onResult);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await flush();
    expect(onResult).toHaveBeenCalledWith(false);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("returns focus to the element focused when confirm() was called, not when the dialog mounted", async () => {
    bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
    function Probe() {
      const { confirm } = useModal();
      return (
        <>
          <button
            onClick={() => {
              void confirm({ title: "Sure?", confirmLabel: "Yes", cancelLabel: "No" });
              // Applying `inert` blurs the active element in real browsers.
              (document.activeElement as HTMLElement).blur();
              screen.getByRole("link", { name: "elsewhere" }).focus();
            }}
          >
            Ask
          </button>
          <a href="#y">elsewhere</a>
        </>
      );
    }
    render(
      <NoticeHost>
        <Probe />
      </NoticeHost>,
    );
    await flush();
    const ask = screen.getByRole("button", { name: "Ask" });
    ask.focus();
    fireEvent.click(ask);
    await flush();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await flush();
    expect(document.activeElement).toBe(ask);
  });

  it("a queued modal whose opener is gone returns focus to the element focused before the first modal", async () => {
    bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
    let ask!: (title: string) => Promise<boolean>;
    function Probe() {
      const { confirm } = useModal();
      ask = (title) => confirm({ title, confirmLabel: "Yes", cancelLabel: "No" });
      return <button onClick={() => void ask("First")}>Ask</button>;
    }
    render(
      <NoticeHost>
        <Probe />
      </NoticeHost>,
    );
    await flush();
    const button = screen.getByRole("button", { name: "Ask" });
    button.focus();
    fireEvent.click(button);
    await flush();
    // Queued while the first modal holds focus: its recorded opener is inside the first modal.
    act(() => void ask("Second"));
    fireEvent.keyDown(screen.getByRole("dialog", { name: "First" }), { key: "Escape" });
    await flush();
    expect(screen.getByRole("dialog", { name: "Second" })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("dialog", { name: "Second" }), { key: "Escape" });
    await flush();
    expect(document.activeElement).toBe(button);
  });

  it("falls back to the main region when the opener left the page", async () => {
    bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
    function Probe() {
      const { confirm } = useModal();
      const [gone, setGone] = useState(false);
      return gone ? null : (
        <button
          onClick={() => {
            void confirm({ title: "Sure?", confirmLabel: "Yes", cancelLabel: "No" });
            setGone(true);
          }}
        >
          Ask
        </button>
      );
    }
    render(
      <NoticeHost>
        <main tabIndex={-1}>
          <Probe />
        </main>
      </NoticeHost>,
    );
    await flush();
    const button = screen.getByRole("button", { name: "Ask" });
    button.focus();
    fireEvent.click(button);
    await flush();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await flush();
    expect(document.activeElement).toBe(screen.getByRole("main"));
  });

  it("Esc closes it even when focus is on the body", async () => {
    const onResult = vi.fn();
    await open(onResult);
    fireEvent.keyDown(document.body, { key: "Escape" });
    await flush();
    expect(onResult).toHaveBeenCalledWith(false);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("Tab from the body lands inside the dialog", async () => {
    await open(() => {});
    const dialog = screen.getByRole("dialog");
    // Focus on the body (jsdom reports the body as the active element).
    const spy = vi.spyOn(document, "activeElement", "get").mockReturnValue(document.body);
    const ev = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    document.body.dispatchEvent(ev);
    spy.mockRestore();
    expect(ev.defaultPrevented).toBe(true);
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
  });

  it("pulls focus back in when it leaves the dialog", async () => {
    await open(() => {});
    (document.activeElement as HTMLElement).blur();
    await flush();
    expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement);
  });

  it("clicking the backdrop keeps focus in the dialog", async () => {
    await open(() => {});
    fireEvent.mouseDown(screen.getByRole("dialog").parentElement!);
    expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement);
  });

  it("marks the rest of the app inert while open and restores it on close", async () => {
    await open(() => {});
    const app = screen.getByRole("link", { name: "outside" }).closest("[inert]");
    expect(app).not.toBeNull();
    expect(app).not.toContainElement(screen.getByRole("dialog"));
    fireEvent.keyDown(document.body, { key: "Escape" });
    await flush();
    expect(document.querySelector("[inert]")).toBeNull();
  });

  it("the confirm button resolves true", async () => {
    const onResult = vi.fn();
    await open(onResult);
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    await flush();
    expect(onResult).toHaveBeenCalledWith(true);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("a second modal waits until the first closes", async () => {
    const results: boolean[] = [];
    function Two() {
      const { confirm } = useModal();
      const [n, setN] = useState(0);
      return (
        <button
          onClick={() => {
            setN(n + 1);
            const title = n === 0 ? "First?" : "Second?";
            void confirm({ title, confirmLabel: "Yes", cancelLabel: "No" }).then((v) => results.push(v));
          }}
        >
          Ask
        </button>
      );
    }
    bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
    render(
      <NoticeHost>
        <Two />
      </NoticeHost>,
    );
    await flush();
    const ask = screen.getByRole("button", { name: "Ask" });
    fireEvent.click(ask);
    fireEvent.click(ask);
    await flush();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(screen.getByRole("dialog", { name: "First?" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Yes" }));
    await flush();
    expect(screen.getByRole("dialog", { name: "Second?" })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await flush();
    expect(results).toEqual([true, false]);
  });
});
