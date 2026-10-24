import { readFileSync } from "node:fs";
import { join } from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { initOptions } from "./options-page";
import { FakeBrowser, WORK_TOKEN } from "./testing/fake-browser";

let fake: FakeBrowser;
let randomCalls: number[];

/** Deterministic `crypto.getRandomValues`: bytes 0, 1, 2, ... */
const crypto = {
  getRandomValues<T extends ArrayBufferView | null>(array: T): T {
    const bytes = array as unknown as Uint8Array;
    randomCalls.push(bytes.length);
    bytes.forEach((_, i) => (bytes[i] = i));
    return array;
  },
};
const EXPECTED_TOKEN = Array.from({ length: 32 }, (_, i) => i.toString(16).padStart(2, "0")).join("");

function loadPage(): void {
  const html = readFileSync(join(import.meta.dirname, "options.html"), "utf8");
  const parsed = new DOMParser().parseFromString(html, "text/html");
  document.body.replaceWith(document.importNode(parsed.body, true));
}

async function open(): Promise<void> {
  loadPage();
  await initOptions(document, fake, crypto);
}

function nameInput(): HTMLInputElement {
  return document.querySelector<HTMLInputElement>("#profile")!;
}
function workBox(): HTMLInputElement {
  return document.querySelector<HTMLInputElement>("#work")!;
}
function status(): string {
  return document.querySelector("#status")!.textContent ?? "";
}
async function save(): Promise<void> {
  document.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
  await vi.waitFor(() => expect(status()).not.toBe(""));
}

beforeEach(() => {
  fake = new FakeBrowser();
  randomCalls = [];
});

describe("the options page", () => {
  it("generates the pairing token once from 32 random bytes and keeps it", async () => {
    await open();
    expect(randomCalls).toEqual([32]);
    expect(fake.store.token).toBe(EXPECTED_TOKEN);
    await open();
    expect(randomCalls).toEqual([32]);
    expect(fake.store.token).toBe(EXPECTED_TOKEN);
  });

  it("replaces a malformed stored token", async () => {
    fake.store = { token: "not-a-token" };
    await open();
    expect(fake.store.token).toBe(EXPECTED_TOKEN);
  });

  it("shows the stored name and work flag", async () => {
    fake.store = { profile: "Work", work: true, token: WORK_TOKEN };
    await open();
    expect(nameInput().value).toBe("Work");
    expect(workBox().checked).toBe(true);
    expect(randomCalls).toEqual([]);
  });

  it("asks for a name and the work flag, both unset at first", async () => {
    await open();
    expect(nameInput().value).toBe("");
    expect(nameInput().maxLength).toBe(64);
    expect(workBox().checked).toBe(false);
    expect(document.body.textContent).toContain("This is my work profile");
  });

  it("saves a trimmed name and the work flag, and points to approval in the app", async () => {
    await open();
    nameInput().value = "  Client A  ";
    workBox().checked = true;
    await save();
    expect(fake.store).toMatchObject({ profile: "Client A", work: true, token: EXPECTED_TOKEN });
    expect(status()).toMatch(/approve/i);
    expect(status()).toContain("Client A");
  });

  it("refuses to mark an unnamed profile as work", async () => {
    await open();
    nameInput().value = "   ";
    workBox().checked = true;
    await save();
    expect(fake.store.work).toBeUndefined();
    expect(status()).toMatch(/name/i);
  });

  it("saves an unmarked profile and says nothing is sent", async () => {
    fake.store = { profile: "Work", work: true, token: WORK_TOKEN };
    await open();
    workBox().checked = false;
    await save();
    expect(fake.store.work).toBe(false);
    expect(status()).toMatch(/nothing/i);
  });

  it("never shows the pairing token", async () => {
    fake.store = { profile: "Work", work: true, token: WORK_TOKEN };
    await open();
    await save();
    const inputs = Array.from(document.querySelectorAll("input"), (i) => i.value).join(" ");
    expect(document.body.innerHTML + inputs).not.toContain(WORK_TOKEN);
  });

  it("Reset pairing replaces the token, keeps the name and work flag, and says to approve again", async () => {
    fake.store = { profile: "Work", work: true, token: WORK_TOKEN };
    await open();
    const reset = document.querySelector<HTMLButtonElement>("#reset")!;
    expect(reset.textContent).toMatch(/reset pairing/i);
    expect(reset.type).toBe("button"); // not a form submit
    reset.click();
    await vi.waitFor(() => expect(status()).not.toBe(""));
    expect(fake.store).toEqual({ profile: "Work", work: true, token: EXPECTED_TOKEN });
    expect(randomCalls).toEqual([32]);
    expect(status()).toMatch(/approve/i);
    expect(status()).toContain("Work");
    expect(document.body.innerHTML).not.toContain(EXPECTED_TOKEN);
  });

  it("explains what Reset pairing is for and that approving replaces the old pairing", async () => {
    await open();
    const text = document.body.textContent ?? "";
    expect(text).toMatch(/revoked/i);
    expect(text).toMatch(/replaces the old pairing/i);
  });

  it("says after a reset that approving replaces the old pairing", async () => {
    fake.store = { profile: "Work", work: true, token: WORK_TOKEN };
    await open();
    document.querySelector<HTMLButtonElement>("#reset")!.click();
    await vi.waitFor(() => expect(status()).not.toBe(""));
    expect(status()).toMatch(/replaces the old pairing/i);
  });
});
