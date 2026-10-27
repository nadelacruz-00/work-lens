import { describe, expect, it } from "vitest";
import fixture from "../../../fixtures/ipc/hidden_reasons.json";
import { copy } from "./copy";
import { HIDDEN_REASONS } from "./ipc/types";

describe("hidden reasons", () => {
  it("the shared fixture equals HIDDEN_REASONS", () => {
    expect(HIDDEN_REASONS).toEqual(fixture);
  });

  it("every reason has an evidence line and a chip label", () => {
    for (const id of fixture) {
      expect(copy.evidence.hidden).toHaveProperty(id);
      expect(copy.feed.chips).toHaveProperty(id);
    }
  });
});
