import { describe, expect, it } from "vitest";
import conf from "../src-tauri/tauri.conf.json";

describe("tauri.conf.json", () => {
  it("the main window keeps the 1024 x 700 floor", () => {
    const main = conf.app.windows.find((w) => w.label === "main");
    expect(main?.minWidth).toBe(1024);
    expect(main?.minHeight).toBe(700);
  });

  it("the main window has no decorations: the header is the titlebar", () => {
    const main = conf.app.windows.find((w) => w.label === "main");
    expect(main?.decorations).toBe(false);
  });
});
