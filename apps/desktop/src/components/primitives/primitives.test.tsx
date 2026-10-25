import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installBridgeMock, type BridgeMock } from "../../test/bridge-mock";
import { Badge } from "./Badge";
import { Chip } from "./Chip";
import { CircularCheckbox } from "./CircularCheckbox";
import { PillButton } from "./PillButton";
import { Segmented } from "./Segmented";
import { StatusDot } from "./StatusDot";
import { SurfaceCard } from "./SurfaceCard";
import { TextField } from "./TextField";

vi.mock("../../ipc/bridge");

let bridge: BridgeMock;
let reduced = false;

function stubMatchMedia() {
  window.matchMedia = ((query: string) => ({
    matches: query.includes("prefers-reduced-motion") ? reduced : false,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    onchange: null,
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
}

function setHidden(hidden: boolean) {
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  reduced = false;
  stubMatchMedia();
  bridge = installBridgeMock();
  setHidden(false);
});
afterEach(() => {
  cleanup();
  bridge.reset();
});

function SegmentedHarness() {
  const [v, setV] = useState<"a" | "b" | "c">("a");
  return (
    <Segmented
      label="Mode"
      value={v}
      onChange={setV}
      options={[
        { value: "a", label: "Alpha" },
        { value: "b", label: "Beta" },
        { value: "c", label: "Gamma" },
      ]}
    />
  );
}

describe("Segmented", () => {
  it("is a radiogroup with roving tabindex", () => {
    render(<SegmentedHarness />);
    expect(screen.getByRole("radiogroup", { name: "Mode" })).toBeInTheDocument();
    const radios = screen.getAllByRole("radio");
    expect(radios.map((r) => r.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
    expect(radios.map((r) => r.getAttribute("tabindex"))).toEqual(["0", "-1", "-1"]);
  });

  it("arrow keys move selection and focus, wrapping", () => {
    render(<SegmentedHarness />);
    const r = (i: number) => screen.getAllByRole("radio")[i]!;
    r(0).focus();
    fireEvent.keyDown(r(0), { key: "ArrowRight" });
    expect(r(1)).toHaveAttribute("aria-checked", "true");
    expect(r(1)).toHaveFocus();
    fireEvent.keyDown(r(1), { key: "ArrowDown" });
    expect(r(2)).toHaveFocus();
    fireEvent.keyDown(r(2), { key: "ArrowRight" });
    expect(r(0)).toHaveAttribute("aria-checked", "true");
    fireEvent.keyDown(r(0), { key: "ArrowLeft" });
    expect(r(2)).toHaveAttribute("aria-checked", "true");
    fireEvent.keyDown(r(2), { key: "ArrowUp" });
    expect(r(1)).toHaveFocus();
  });

  it("clicking an item selects it", () => {
    render(<SegmentedHarness />);
    fireEvent.click(screen.getByRole("radio", { name: "Gamma" }));
    expect(screen.getByRole("radio", { name: "Gamma" })).toHaveAttribute("aria-checked", "true");
  });
});

describe("CircularCheckbox", () => {
  it("is a checkbox that Space toggles", () => {
    const onChange = vi.fn();
    render(<CircularCheckbox checked={false} onChange={onChange} label="Done" />);
    const box = screen.getByRole("checkbox", { name: "Done" });
    expect(box).toHaveAttribute("aria-checked", "false");
    fireEvent.keyDown(box, { key: " " });
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("click toggles and reflects checked", () => {
    const onChange = vi.fn();
    render(<CircularCheckbox checked onChange={onChange} label="Done" />);
    const box = screen.getByRole("checkbox", { name: "Done" });
    expect(box).toHaveAttribute("aria-checked", "true");
    fireEvent.click(box);
    expect(onChange).toHaveBeenCalledWith(false);
  });
});

describe("TextField", () => {
  it("wires the error to the input", () => {
    render(<TextField label="Key" value="" onChange={() => {}} error="Check this value." />);
    const input = screen.getByLabelText("Key");
    expect(input).toHaveAttribute("aria-invalid", "true");
    const err = screen.getByText("Check this value.");
    expect(input.getAttribute("aria-describedby")).toBe(err.id);
    expect(err.className).toContain("text-coral-ink");
  });

  it("has no invalid state without an error and reports typing", () => {
    const onChange = vi.fn();
    render(<TextField label="Key" value="" onChange={onChange} />);
    const input = screen.getByLabelText("Key");
    expect(input).not.toHaveAttribute("aria-invalid", "true");
    expect(input).not.toHaveAttribute("aria-describedby");
    fireEvent.change(input, { target: { value: "x" } });
    expect(onChange).toHaveBeenCalledWith("x");
  });
});

describe("Badge", () => {
  it("labels the count", () => {
    render(<Badge count={3} />);
    expect(screen.getByLabelText("3 pending")).toHaveTextContent("3");
  });
});

describe("wl-focus on every primitive", () => {
  it("applies the focus ring class", () => {
    render(
      <div>
        <PillButton variant="primary">Go</PillButton>
        <PillButton variant="secondary">Two</PillButton>
        <PillButton variant="quiet">Three</PillButton>
        <SegmentedHarness />
        <CircularCheckbox checked={false} onChange={() => {}} label="Done" />
        <Chip tone="sage" onClick={() => {}}>
          Tag
        </Chip>
        <TextField label="Key" value="" onChange={() => {}} />
      </div>,
    );
    const interactive = [
      ...screen.getAllByRole("button"),
      ...screen.getAllByRole("radio"),
      screen.getByRole("checkbox"),
      screen.getByLabelText("Key"),
    ];
    expect(interactive.length).toBe(9);
    for (const el of interactive) expect(el.className).toContain("wl-focus");
  });

  it("renders the static primitives", () => {
    render(
      <SurfaceCard title="Today">
        <Chip tone="neutral">Plain</Chip>
        <StatusDot tone="accent" pulse={false} />
      </SurfaceCard>,
    );
    expect(screen.getByRole("heading", { name: "Today" })).toBeInTheDocument();
    expect(screen.getByText("Plain")).toBeInTheDocument();
  });
});

describe("StatusDot pulse", () => {
  const pulsing = () => screen.getByTestId("dot").className.includes("wl-breathe");
  const dot = () => <StatusDot tone="accent" pulse data-testid="dot" />;

  it("breathes when allowed", () => {
    render(dot());
    expect(pulsing()).toBe(true);
  });

  it("never breathes when pulse is false", () => {
    render(<StatusDot tone="accent" pulse={false} data-testid="dot" />);
    expect(pulsing()).toBe(false);
  });

  it("is static under prefers-reduced-motion", () => {
    reduced = true;
    render(dot());
    expect(pulsing()).toBe(false);
  });

  it("stops while document.hidden and restarts when visible", () => {
    render(dot());
    act(() => setHidden(true));
    expect(pulsing()).toBe(false);
    act(() => setHidden(false));
    expect(pulsing()).toBe(true);
  });

  it("stops after window-hidden {hidden:true} and returns after {hidden:false}", async () => {
    render(dot());
    await act(async () => {});
    act(() => bridge.emit("window-hidden", { hidden: true }));
    expect(pulsing()).toBe(false);
    act(() => bridge.emit("window-hidden", { hidden: false }));
    expect(pulsing()).toBe(true);
  });

  it("also understands the bare boolean payload Rust emits", async () => {
    render(dot());
    await act(async () => {});
    act(() => bridge.emit("window-hidden", true));
    expect(pulsing()).toBe(false);
    act(() => bridge.emit("window-hidden", false));
    expect(pulsing()).toBe(true);
  });
});
