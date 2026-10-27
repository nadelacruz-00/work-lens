import { describe, expect, it } from "vitest";
import type { ConditionId, NoticeChange, NoticePayload } from "../ipc/types";
import { initialNoticeState, noticeReducer, topCondition, type NoticeAction, type NoticeState } from "./reducer";

const none: NoticePayload = { kind: "none" };
const set = (seq: number, id: ConditionId, payload: NoticePayload = none): NoticeAction => ({
  type: "notice",
  change: { seq, id, active: true, payload },
});
const clear = (seq: number, id: ConditionId): NoticeAction => ({
  type: "notice",
  change: { seq, id, active: false, payload: none },
});
const snap = (seq: number, active: NoticeChange[]): NoticeAction => ({
  type: "snapshot",
  snapshot: { seq, active },
});
const entry = (seq: number, id: ConditionId, payload: NoticePayload = none): NoticeChange => ({
  seq,
  id,
  active: true,
  payload,
});
const run = (...actions: NoticeAction[]): NoticeState => actions.reduce(noticeReducer, initialNoticeState);

// Every condition with the payload it carries, for the per-condition clear tests.
const PAYLOADS: [ConditionId, NoticePayload][] = [
  ["picking", none],
  ["keystore_locked", none],
  ["disk_full", none],
  ["extension", { kind: "extension", state: "gone", need: null, found: null }],
  ["helper_outdated", none],
  ["browser_link", none],
  ["api_key", { kind: "apiKey", state: "missing" }],
  ["credits_exhausted", none],
  ["spending_cap", none],
  ["frames_waiting", { kind: "framesWaiting", count: 3 }],
  ["capture_cap", none],
  ["frames_lost", { kind: "framesLost", from: "09:00", to: "09:30", cause: "crash" }],
];

describe("noticeReducer", () => {
  it("priority picks the higher of two active conditions", () => {
    const s = run(set(1, "frames_waiting", { kind: "framesWaiting", count: 2 }), set(2, "disk_full"));
    expect(topCondition(s)?.id).toBe("disk_full");
    const s2 = run(set(1, "capture_cap"), set(2, "frames_lost", PAYLOADS.find(([id]) => id === "frames_lost")![1]), set(3, "spending_cap"));
    expect(topCondition(s2)?.id).toBe("spending_cap");
    expect(topCondition(initialNoticeState)).toBeNull();
  });

  it.each(PAYLOADS)("clears %s", (id, payload) => {
    const other: ConditionId = id === "capture_cap" ? "picking" : "capture_cap";
    const s = run(set(1, other), set(2, id, payload));
    expect(s.active[id]).toEqual(payload);
    const cleared = noticeReducer(s, clear(3, id));
    expect(cleared.active[id]).toBeUndefined();
    expect(topCondition(cleared)?.id).toBe(other);
  });

  it("ignores a change that is not newer than the stored seq", () => {
    const s = run(set(5, "disk_full"), set(5, "disk_full", { kind: "none" }), clear(4, "disk_full"));
    expect(s.active.disk_full).toBeDefined();
    expect(s.seq.disk_full).toBe(5);
  });

  it("a_clear_that_beats_the_snapshot_wins", () => {
    // Keystore unlocked during launch: the clear (seq 7) arrives before a snapshot (seq 6) that still lists it.
    const s = run(set(3, "keystore_locked"), clear(7, "keystore_locked"), snap(6, [entry(3, "keystore_locked")]));
    expect(s.active.keystore_locked).toBeUndefined();
    // Even an entry stamped with a seq equal to the global one cannot undo a later clear.
    const s2 = run(clear(7, "keystore_locked"), snap(6, [entry(6, "keystore_locked")]));
    expect(s2.active.keystore_locked).toBeUndefined();
  });

  it("a snapshot clears a condition it omits only when its seq is newer", () => {
    const base = run(set(4, "disk_full"));
    expect(noticeReducer(base, snap(3, [])).active.disk_full).toBeDefined();
    expect(noticeReducer(base, snap(5, [])).active.disk_full).toBeUndefined();
  });

  it("a stale set arriving after a snapshot that omitted the condition is ignored", () => {
    // The snapshot (seq 5) is authoritative: it did not list disk_full, so a set stamped 4 is older news.
    const s = run(snap(5, []), set(4, "disk_full"));
    expect(s.active.disk_full).toBeUndefined();
    // A set newer than the snapshot still applies.
    expect(noticeReducer(s, set(6, "disk_full")).active.disk_full).toEqual(none);
  });

  it("subscribe→snapshot→event and subscribe→event→snapshot converge", () => {
    const snapshot = snap(5, [entry(2, "keystore_locked"), entry(5, "frames_waiting", PAYLOADS.find(([id]) => id === "frames_waiting")![1])]);
    const events = [
      clear(6, "keystore_locked"),
      set(7, "frames_waiting", { kind: "framesWaiting", count: 9 }),
      set(8, "capture_cap"),
    ];
    const a = run(snapshot, ...events);
    const b = run(...events, snapshot);
    expect(a).toEqual(b);
    expect(a.active.keystore_locked).toBeUndefined();
    expect(a.active.frames_waiting).toEqual({ kind: "framesWaiting", count: 9 });
    expect(a.active.capture_cap).toEqual(none);
  });

  it("a third toast evicts the oldest", () => {
    const s = run(
      { type: "toast", id: 1, text: "one" },
      { type: "toast", id: 2, text: "two" },
      { type: "toast", id: 3, text: "three" },
    );
    expect(s.toasts.map((t) => t.text)).toEqual(["two", "three"]);
    expect(noticeReducer(s, { type: "toastExpired", id: 2 }).toasts.map((t) => t.id)).toEqual([3]);
    expect(noticeReducer(s, { type: "toastExpired", id: 1 })).toEqual(s);
  });

  it("a second modal waits until the first closes", () => {
    const req = (id: number) => ({ id, title: `t${id}`, confirmLabel: "Yes", cancelLabel: "No" });
    const s = run({ type: "modalOpen", request: req(1) }, { type: "modalOpen", request: req(2) });
    expect(s.modals.map((m) => m.id)).toEqual([1, 2]);
    expect(s.modals[0]?.id).toBe(1);
    expect(noticeReducer(s, { type: "modalClose", id: 1 }).modals.map((m) => m.id)).toEqual([2]);
  });
});
