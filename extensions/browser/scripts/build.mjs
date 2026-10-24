#!/usr/bin/env node
// Builds the unpacked extensions: <out>/chromium and <out>/firefox (default
// out: dist/). Each holds manifest.json (from manifest.<target>.json),
// background.js and options.js (classic IIFE bundles: a Chromium service
// worker without "type": "module" and Firefox background.scripts both load
// them), options.html and protocol.json. pack.sh zips them.

import { copyFileSync, mkdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const root = resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const outFlag = process.argv.indexOf("--out");
const out = resolve(outFlag > 0 && process.argv[outFlag + 1] ? process.argv[outFlag + 1] : join(root, "dist"));
const stage = join(out, ".stage");

rmSync(stage, { recursive: true, force: true });
for (const entry of ["background", "options"]) {
  await build({
    root,
    configFile: false,
    logLevel: "warn",
    build: {
      outDir: stage,
      emptyOutDir: false,
      target: "es2022",
      minify: false,
      lib: {
        entry: join(root, "src", `${entry}.ts`),
        formats: ["iife"],
        name: `worklens_${entry}`,
        fileName: () => `${entry}.js`,
      },
    },
  });
}

for (const target of ["chromium", "firefox"]) {
  const dir = join(out, target);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  copyFileSync(join(root, `manifest.${target}.json`), join(dir, "manifest.json"));
  copyFileSync(join(root, "protocol.json"), join(dir, "protocol.json"));
  copyFileSync(join(root, "src", "options.html"), join(dir, "options.html"));
  for (const file of ["background.js", "options.js"]) copyFileSync(join(stage, file), join(dir, file));
}
rmSync(stage, { recursive: true, force: true });
console.log(`built ${join(out, "chromium")} and ${join(out, "firefox")}`);
