import { describe, expect, it } from "vitest";
import { ensureToken, isToken } from "./settings";
import { FakeBrowser, WORK_TOKEN } from "./testing/fake-browser";

/** `getRandomValues` filling every byte with `n`. */
const fill = (n: number) => ({
  getRandomValues<T extends ArrayBufferView | null>(array: T): T {
    (array as unknown as Uint8Array).fill(n);
    return array;
  },
});

describe("ensureToken", () => {
  it("keeps an existing token", async () => {
    const fake = new FakeBrowser();
    fake.store = { token: WORK_TOKEN };
    expect(await ensureToken(fake.storage.local, fill(1))).toBe(WORK_TOKEN);
    expect(fake.store.token).toBe(WORK_TOKEN);
  });

  it("two concurrent first runs end with one token that both callers return", async () => {
    const fake = new FakeBrowser();
    const [a, b] = await Promise.all([
      ensureToken(fake.storage.local, fill(1)),
      ensureToken(fake.storage.local, fill(2)),
    ]);
    expect(isToken(fake.store.token)).toBe(true);
    expect(a).toBe(fake.store.token);
    expect(b).toBe(fake.store.token);
  });
});
