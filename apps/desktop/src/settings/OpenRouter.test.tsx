import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import type { KeyTest, OpenRouterView } from "../ipc/types";
import { OpenRouter } from "./OpenRouter";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);
const view = (over: Partial<OpenRouterView> = {}): OpenRouterView => ({
  hasKey: true,
  keyVerified: false,
  model: "google/gemini-2.5-flash",
  fallbackModels: [],
  ...over,
});

async function mount(v = view()) {
  bridge.handle("get_openrouter", () => v);
  render(
    <NoticeHost>
      <OpenRouter />
    </NoticeHost>,
  );
  await flush();
}

async function test(result: KeyTest) {
  bridge.handle("test_key", () => result);
  fireEvent.click(screen.getByRole("button", { name: "Test key" }));
  await flush();
}

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

describe("OpenRouter settings", () => {
  it("the four Test key lines and their ink tokens", async () => {
    await mount();
    await test({ result: "works", usageUsd: 1.234, limitUsd: 10 });
    expect(screen.getByText("Key works · $1.23 of $10.00 used")).toHaveClass("text-sage-ink");
    await test({ result: "works", usageUsd: 1, limitUsd: null });
    expect(screen.getByText("Key works · no spending limit")).toHaveClass("text-sage-ink");
    await test({ result: "rejected" });
    expect(screen.getByText("Key rejected")).toHaveClass("text-coral-ink");
    await test({ result: "unreachable" });
    expect(screen.getByText("Couldn't reach OpenRouter")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("Retry re-tests", async () => {
    await mount();
    await test({ result: "unreachable" });
    bridge.handle("test_key", () => ({ result: "works", usageUsd: 0, limitUsd: null }));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(calls("test_key")).toHaveLength(2);
    expect(screen.getByText("Key works · no spending limit")).toBeInTheDocument();
  });

  it("stored key is never shown", async () => {
    await mount();
    expect(screen.getByText("Key saved")).toBeInTheDocument();
    expect(screen.queryByLabelText("OpenRouter API key")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Replace" }));
    const field = screen.getByLabelText("OpenRouter API key");
    expect(field).toHaveAttribute("type", "password");
    expect(field).toHaveValue("");
  });

  it("saves a pasted key and reports a locked keystore inline", async () => {
    await mount(view({ hasKey: false }));
    bridge.handle("set_api_key", () => {
      throw { code: "keystore", message: "The keyring is locked or unavailable." };
    });
    fireEvent.change(screen.getByLabelText("OpenRouter API key"), { target: { value: "sk-or-example" } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    await flush();
    expect(screen.getByText("Keystore locked; the key wasn't saved")).toBeInTheDocument();
    bridge.handle("set_api_key", () => view());
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    await flush();
    expect(screen.getAllByText("Key saved").length).toBeGreaterThan(0);
    expect(screen.queryByLabelText("OpenRouter API key")).toBeNull();
    expect(screen.queryByDisplayValue("sk-or-example")).toBeNull();
  });

  it("saves the model and comma-separated fallbacks", async () => {
    await mount();
    bridge.handle("set_models", (a: { model: string; fallbackModels: string[] }) =>
      view({ model: a.model, fallbackModels: a.fallbackModels.map((m) => m.trim()).filter(Boolean) }),
    );
    expect(screen.getByText("Any OpenRouter vision model id")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Fallback models"), { target: { value: "a/b, c/d" } });
    fireEvent.click(screen.getByRole("button", { name: "Save models" }));
    await flush();
    expect(calls("set_models")[0]?.args).toEqual({ model: "google/gemini-2.5-flash", fallbackModels: ["a/b", " c/d"] });
    expect(screen.getByLabelText("Fallback models")).toHaveValue("a/b, c/d");
  });

  it("a failed read shows an inline error and Retry reads again", async () => {
    bridge.handle("get_openrouter", () => {
      throw { code: "internal", message: "x" };
    });
    render(
      <NoticeHost>
        <OpenRouter />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Couldn't read the OpenRouter settings.")).toBeInTheDocument();
    bridge.handle("get_openrouter", () => view());
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(screen.getByText("Key saved")).toBeInTheDocument();
  });

  it("Replace can be cancelled", async () => {
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Replace" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByText("Key saved")).toBeInTheDocument();
  });
});
