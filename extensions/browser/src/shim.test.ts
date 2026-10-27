import { describe, expect, it } from "vitest";
import { getExtensionApi } from "./shim";
import { FakeBrowser } from "./testing/fake-browser";

describe("getExtensionApi", () => {
  it("uses `browser` when it exists (Firefox, Zen also define `chrome`)", () => {
    const browser = new FakeBrowser();
    const chrome = new FakeBrowser();
    expect(getExtensionApi({ browser, chrome })).toBe(browser);
  });

  it("falls back to `chrome` (Chromium, Brave, Chrome)", () => {
    const chrome = new FakeBrowser();
    expect(getExtensionApi({ chrome })).toBe(chrome);
  });

  it("ignores a `chrome` object without extension APIs (a plain web page)", () => {
    expect(() => getExtensionApi({ chrome: {} })).toThrow(/extension API/);
  });

  it("throws when neither namespace exists", () => {
    expect(() => getExtensionApi({})).toThrow(/extension API/);
  });
});
