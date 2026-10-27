import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { NavProvider, useNav } from "./nav";

describe("useNav", () => {
  it("every openSettings call is a new request, even for the same anchor", () => {
    const { result } = renderHook(() => useNav(), { wrapper: NavProvider });
    const first = result.current.settingsRequest;
    act(() => result.current.openSettings("capture"));
    const second = result.current.settingsRequest;
    act(() => result.current.openSettings("capture"));
    expect(second).toBeGreaterThan(first);
    expect(result.current.settingsRequest).toBeGreaterThan(second);
    expect(result.current.anchor).toBe("capture");
  });
});
