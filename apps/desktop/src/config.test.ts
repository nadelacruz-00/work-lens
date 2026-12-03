import { describe, expect, it } from "vitest";
import conf from "../src-tauri/tauri.conf.json";

describe("tauri.conf.json", () => {
  it("the main window keeps the 1024 x 700 floor", () => {
    const main = conf.app.windows.find((w) => w.label === "main");
    expect(main?.minWidth).toBe(1024);
    expect(main?.minHeight).toBe(700);
  });

  it("the main window overlays the header under the native traffic lights", () => {
    const main = conf.app.windows.find((w) => w.label === "main");
    expect(main?.titleBarStyle).toBe("Overlay");
    expect(main?.hiddenTitle).toBe(true);
    expect(main && "decorations" in main).toBe(false);
  });

  it("the app binary cannot collide with the worklens sidecar on case-insensitive APFS", () => {
    // Both land in Contents/MacOS: "WorkLens" would overwrite "worklens".
    expect(conf.mainBinaryName).toBe("worklens-desktop");
    expect(conf.bundle.externalBin).toEqual(["binaries/worklens"]);
  });

  it("bundles a macOS app and dmg for macOS 14 or later", () => {
    expect(conf.bundle.targets).toEqual(["app", "dmg"]);
    expect(conf.bundle.macOS.minimumSystemVersion).toBe("14.0");
  });
});
