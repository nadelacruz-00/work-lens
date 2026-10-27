import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import chromium from "../manifest.chromium.json";
import firefox from "../manifest.firefox.json";
import pkg from "../package.json";
import protocol from "../protocol.json";

const PERMISSIONS = ["nativeMessaging", "storage", "tabs"];

describe("manifest.chromium.json", () => {
  it("is MV3 with a background service worker, the three permissions and a public key", () => {
    expect(chromium.manifest_version).toBe(3);
    expect(chromium.background).toEqual({ service_worker: "background.js" });
    expect([...chromium.permissions].sort()).toEqual(PERMISSIONS);
    expect(chromium.key).toMatch(/^MIIBIjAN[A-Za-z0-9+/]+=*$/);
    expect(chromium.options_ui).toEqual({ page: "options.html", open_in_tab: true });
    expect(chromium.incognito).toBe("not_allowed");
  });
});

describe("manifest.firefox.json", () => {
  it("is MV3 with background.scripts, the three permissions and the gecko id", () => {
    expect(firefox.manifest_version).toBe(3);
    expect(firefox.background).toEqual({ scripts: ["background.js"] });
    expect([...firefox.permissions].sort()).toEqual(PERMISSIONS);
    expect(firefox.browser_specific_settings.gecko.id).toBe("worklens@nadelacruz-00.github.io");
    expect(firefox.options_ui).toEqual({ page: "options.html", open_in_tab: true });
    expect(firefox.incognito).toBe("not_allowed");
    expect(firefox).not.toHaveProperty("key");
  });
});

describe("versions", () => {
  it("both manifests carry the package version", () => {
    expect(chromium.version).toBe(pkg.version);
    expect(firefox.version).toBe(pkg.version);
  });

  it("protocol.json says protocol 1, the same PROTOCOL as core::browser_protocol", () => {
    expect(protocol).toEqual({
      protocol: 1,
      hostName: "com.nadelacruz.worklens",
      maxUrlBytes: 2048,
      maxTitleBytes: 1024,
    });
    const rust = readFileSync(
      join(import.meta.dirname, "../../../crates/core/src/browser_protocol.rs"),
      "utf8",
    );
    const core = /pub const PROTOCOL: u32 = (\d+);/.exec(rust);
    expect(core?.[1]).toBe(String(protocol.protocol));
  });
});
