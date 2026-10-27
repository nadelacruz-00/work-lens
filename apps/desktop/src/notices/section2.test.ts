import { describe, expect, it } from "vitest";
import { copy } from "../copy";
import { CONDITION_ORDER } from "./conditions";
import { SECTION2_ROWS } from "./section2";

const PRIMITIVES = ["status", "toast", "modal", "inline", "feed", "gtk", "none"];

describe("Section 2 rows", () => {
  it("has 29 rows with distinct error classes", () => {
    expect(SECTION2_ROWS).toHaveLength(29);
    expect(new Set(SECTION2_ROWS.map((r) => r.error)).size).toBe(29);
  });

  it("maps each row to exactly one primitive", () => {
    for (const row of SECTION2_ROWS) {
      expect(PRIMITIVES.filter((p) => p === row.primitive)).toHaveLength(1);
      // A condition belongs only to a status row.
      expect(row.condition !== undefined).toBe(row.primitive === "status");
    }
  });

  it("puts every status row's condition in CONDITION_ORDER", () => {
    for (const row of SECTION2_ROWS.filter((r) => r.primitive === "status")) {
      expect(CONDITION_ORDER).toContain(row.condition);
    }
  });

  it("gives every condition copy in copy.ts", () => {
    for (const id of CONDITION_ORDER) {
      const entry = (copy.notices.conditions as Record<string, unknown>)[id];
      expect(entry, id).toBeTruthy();
    }
  });

  it("follows the spec for the called-out rows", () => {
    const by = (e: string) => SECTION2_ROWS.find((r) => r.error === e);
    expect(by("TrayError::NoHost")).toMatchObject({ primitive: "status", condition: "extension" });
    expect(by("ClipboardError")?.primitive).toBe("inline");
    expect(by("HostError::AppAbsent / BufferFull")?.primitive).toBe("inline");
    for (const e of ["ModelUnavailable (404)", "Refusal / Empty", "GateDenied"]) expect(by(e)?.primitive).toBe("feed");
    for (const e of ["SchemaTooNew", "Migration"]) expect(by(e)?.primitive).toBe("gtk");
    expect(by("catch-all (command boundary)")?.primitive).toBe("toast");
  });
});
