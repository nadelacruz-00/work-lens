// The browser code is type-checked without Node types: the background
// against ES2022 + WebWorker, the options page against ES2022 + DOM.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "..");
const tsc = join(root, "node_modules/.bin/tsc");

/** Type-checks `code` as one file under `config`; true when it compiles. */
function compiles(config: string, code: string): { ok: boolean; output: string } {
  // Inside the package, so type packages resolve exactly as for src/.
  const cache = join(root, "node_modules", ".cache");
  mkdirSync(cache, { recursive: true });
  const dir = mkdtempSync(join(cache, "worklens-tsc-"));
  try {
    writeFileSync(join(dir, "probe.ts"), `${code}\nexport {};\n`);
    writeFileSync(
      join(dir, "tsconfig.json"),
      JSON.stringify({ extends: join(root, config), files: [join(dir, "probe.ts")], include: [] }),
    );
    const run = spawnSync(tsc, ["-p", join(dir, "tsconfig.json")], { encoding: "utf8" });
    return { ok: run.status === 0, output: `${run.stdout}${run.stderr}` };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("tsconfig.worker.json (background)", () => {
  it("rejects Node globals", () => {
    expect(compiles("tsconfig.worker.json", "export const h = process.env.HOME;").ok).toBe(false);
    expect(compiles("tsconfig.worker.json", 'export const b = Buffer.from("x");').ok).toBe(false);
  });

  it("rejects the DOM", () => {
    expect(compiles("tsconfig.worker.json", "export const t = document.title;").ok).toBe(false);
  });

  it("accepts worker globals", () => {
    const r = compiles(
      "tsconfig.worker.json",
      "self.setTimeout(() => {}, 1); crypto.getRandomValues(new Uint8Array(1)); console.warn('x');",
    );
    expect(r.ok, r.output).toBe(true);
  });
});

describe("tsconfig.page.json (options page)", () => {
  it("rejects Node globals", () => {
    expect(compiles("tsconfig.page.json", "export const h = process.env.HOME;").ok).toBe(false);
  });

  it("accepts the DOM", () => {
    const r = compiles("tsconfig.page.json", "export const t: string = document.title;");
    expect(r.ok, r.output).toBe(true);
  });
});
