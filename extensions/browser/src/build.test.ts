import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "..");
let out: string;

beforeAll(() => {
  out = mkdtempSync(join(tmpdir(), "worklens-ext-build-"));
  const run = spawnSync(process.execPath, [join(root, "scripts/build.mjs"), "--out", out], {
    cwd: root,
    encoding: "utf8",
  });
  expect(run.status, run.stderr).toBe(0);
}, 60_000);

afterAll(() => {
  if (out) rmSync(out, { recursive: true, force: true });
});

const read = (...p: string[]) => readFileSync(join(out, ...p), "utf8");

describe.each([
  ["chromium", "manifest.chromium.json"],
  ["firefox", "manifest.firefox.json"],
])("the %s build", (target, manifest) => {
  it("holds exactly the manifest, both scripts, the options page and protocol.json", () => {
    expect(readdirSync(join(out, target)).sort()).toEqual([
      "background.js",
      "manifest.json",
      "options.html",
      "options.js",
      "protocol.json",
    ]);
    expect(JSON.parse(read(target, "manifest.json"))).toEqual(
      JSON.parse(readFileSync(join(root, manifest), "utf8")),
    );
    expect(JSON.parse(read(target, "protocol.json"))).toEqual(JSON.parse(readFileSync(join(root, "protocol.json"), "utf8")));
  });

  it("ships classic scripts (no module syntax) that never console.log", () => {
    for (const file of ["background.js", "options.js"]) {
      const js = read(target, file);
      expect(js).not.toMatch(/^\s*(import|export)\s/m);
      expect(js).not.toContain("console.log");
    }
    expect(read(target, "background.js")).toContain('"com.nadelacruz.worklens"');
  });
});
