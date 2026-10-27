import { describe, expect, it } from "vitest";

// Static scanning has residual blind spots: a colour or the forbidden prop built
// at runtime from pieces, a value pulled from an external file, or an obscure
// colour syntax not listed below will slip through. This test catches the
// honest mistakes; code review catches the rest.

// This file holds colour fixtures for its own rules, so it is exempt from the
// colour scans (never from the unsafe-HTML scans).
const COLOUR_ALLOWED = new Set(["styles/theme.css", "styles/theme.pairs.json", "source-rules.test.ts"]);
const j = (...p: string[]) => p.join("");

// Hex colour: 6/8 digits anywhere a word does not precede the "#"; 3/4 digits
// only when the value ends like a declaration, a list item or a string (";",
// ")", "}", a quote, "]", ",", "!important" or the line end), so CSS id
// selectors followed by "{" or a combinator are not flagged. An SVG fragment
// reference (`url(#id)`) is never a colour.
const NOT_A_REF = "(?<![\\w&/])(?<!url\\(\\s*['\"]?)";
export const HEX = new RegExp(
  j(
    NOT_A_REF,
    "#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6})(?![\\w-])|",
    NOT_A_REF,
    "#[0-9a-fA-F]{3,4}(?![\\w-])(?=\\s*(?:[;)}'\"`\\],!]|$))",
  ),
  "m",
);
export const COLOUR_FN = new RegExp(j("\\b(?:rg", "ba?|hs", "la?|hwb|oklch|oklab|lch|lab|color|color-mix)\\("), "i");
export const ARBITRARY_COLOUR = new RegExp(j("-\\[(?:#|rg", "b|hs", "l|hwb|oklch|oklab|lch|lab|color)"), "i");
export const UNSAFE_HTML = new RegExp(j("danger", "ously[\\s'\"`+,;]*Set", "Inner", "HTML"), "i");
export const HTML_KEY = new RegExp(j("__", "html"), "i");

const raw = import.meta.glob(["/src/**/*.{ts,tsx,css,json,html}", "/index.html"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;
const files = Object.entries(raw).map(([path, text]) => ({ rel: path.replace(/^\/(src\/)?/, ""), text }));

function offenders(re: RegExp, allowed: Set<string> = new Set()): string[] {
  return files.filter((f) => !allowed.has(f.rel) && re.test(f.text)).map((f) => f.rel);
}

describe("source rules", () => {
  it("scans src and index.html", () => {
    expect(files.length).toBeGreaterThan(10);
    expect(files.some((f) => f.rel === "index.html")).toBe(true);
  });

  it("no hex colour literal outside theme.css", () => {
    expect(offenders(HEX, COLOUR_ALLOWED)).toEqual([]);
  });

  it("no colour function or arbitrary Tailwind colour outside theme.css", () => {
    expect(offenders(COLOUR_FN, COLOUR_ALLOWED)).toEqual([]);
    expect(offenders(ARBITRARY_COLOUR, COLOUR_ALLOWED)).toEqual([]);
  });

  it("no raw-HTML injection, including split spellings and __html keys", () => {
    expect(offenders(UNSAFE_HTML)).toEqual([]);
    expect(offenders(HTML_KEY)).toEqual([]);
  });
});

describe("the rules themselves", () => {
  it.each([
    "color: #abc;",
    'const c = "#a1b2c3";',
    "border: 1px solid #fff;",
    "bg-[#eb6200]",
    "fill: #12345678;",
    "grad: #abc, white",
    "color: #fff !important;",
  ])("flags a hex colour in %s", (s) => expect(HEX.test(s)).toBe(true));

  it.each([
    "#root { margin: 0 }",
    "a #add { x: y }",
    "url(page.html#section)",
    "// issue #123 fixed",
    "#abcdefg",
    "fill: url(#face);",
    'mask="url(#bead)"',
    "clip-path: url( '#facade' );",
  ])(
    "leaves %s alone",
    (s) => expect(HEX.test(s)).toBe(false),
  );

  it.each(["rgb(0 0 0)", "rgba(1,2,3,.5)", "hsl(10 10% 10%)", "hsla(1,2%,3%,1)", "hwb(1 2% 3%)", "text-[rgb(1,2,3)]", "bg-[#abc]", "x-[hsl(1,2%,3%)]"])(
    "flags a colour function or arbitrary value in %s",
    (s) => expect(COLOUR_FN.test(s) || ARBITRARY_COLOUR.test(s)).toBe(true),
  );

  it.each(["label(x)", "bg-canvas", "w-[12px]"])("does not flag %s", (s) =>
    expect(COLOUR_FN.test(s) || ARBITRARY_COLOUR.test(s)).toBe(false),
  );

  it.each([
    j("danger", "ouslySet", "InnerHTML"),
    j('"danger', 'ously" + "Set', 'InnerHTML"'),
    j("danger", "ously", "`+`", "Set", "InnerHTML"),
    j("{ __", "html: x }"),
  ])("flags the unsafe-HTML form %s", (s) => expect(UNSAFE_HTML.test(s) || HTML_KEY.test(s)).toBe(true));
});
