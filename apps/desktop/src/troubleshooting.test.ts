// docs/TROUBLESHOOTING.md has one `###` heading per user-visible notice, and the heading is the
// notice's copy exactly as copy.ts spells it (placeholders such as {need} included). Only the
// curated groups listed in `notices` below are checked (status bar conditions, startup dialogs, the
// quit dialog, the failed-batch row and the clipboard fallback); a notice added in another copy group must be added
// to that list. The doc is read with node's fs rather than a
// vite `?raw` import so the file needs no dev-server allow-list and the check reads what is on disk.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { copy } from "./copy";

// Under jsdom `import.meta.url` is not a file URL, but vite-node still provides the module's directory.
const here = (import.meta as unknown as { dirname: string }).dirname;
const doc = readFileSync(`${here}/../../../docs/TROUBLESHOOTING.md`, "utf8");
const headings = new Set(
  doc
    .split("\n")
    .filter((line) => line.startsWith("### "))
    .map((line) => line.slice(4).trim()),
);

function strings(node: unknown): string[] {
  if (typeof node === "string") return [node];
  if (node && typeof node === "object") return Object.values(node).flatMap(strings);
  return [];
}

const notices: Record<string, string[]> = {
  "status bar conditions (copy.notices.conditions)": strings(copy.notices.conditions),
  "startup dialogs (copy.startup)": strings(copy.startup),
  "quit dialog (copy.window.quit.title)": [copy.window.quit.title],
  "failed batch row (copy.feed.failed.title)": [copy.feed.failed.title],
  "clipboard fallback (copy.studio.fallback.title)": [copy.studio.fallback.title],
};

describe("TROUBLESHOOTING.md", () => {
  for (const [group, texts] of Object.entries(notices)) {
    it(`has a heading for every string of ${group}`, () => {
      expect(texts.length).toBeGreaterThan(0);
      const missing = texts.filter((text) => !headings.has(text));
      expect(missing).toEqual([]);
    });
  }
});
