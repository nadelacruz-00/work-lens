import { describe, expect, it } from "vitest";

const SELF = "source-rules.test.ts";
const HEX_ALLOWED = new Set(["styles/theme.css", "styles/theme.pairs.json", SELF, "styles/theme.test.ts"]);

// Every text file under src/, read raw at build time (no node types needed).
const raw = import.meta.glob("/src/**/*.{ts,tsx,css,json,html}", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;
const files = Object.entries(raw).map(([path, text]) => ({ rel: path.replace(/^\/src\//, ""), text }));

describe("source rules", () => {
  it("no hex colour literal outside theme.css", () => {
    const hex = /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b/;
    const offenders = files
      .filter((f) => !HEX_ALLOWED.has(f.rel))
      .filter((f) => hex.test(f.text))
      .map((f) => f.rel);
    expect(files.length).toBeGreaterThan(10);
    expect(offenders).toEqual([]);
  });

  it("no dangerouslySetInnerHTML anywhere", () => {
    const needle = ["dangerously", "SetInnerHTML"].join("");
    const offenders = files.filter((f) => f.rel !== SELF && f.text.includes(needle)).map((f) => f.rel);
    expect(offenders).toEqual([]);
  });
});
