import type { HelperStatus, PairingState, PrivacyView, ProfileView } from "../ipc/types";

export const profile = (over: Partial<ProfileView> = {}): ProfileView => ({
  id: 1,
  browser: "firefox",
  name: "Work",
  firstSeenMs: new Date(2025, 9, 24, 10, 42).getTime(),
  supersedes: null,
  supported: true,
  ...over,
});

export const pairingState = (over: Partial<PairingState> = {}): PairingState => ({
  version: 1,
  pending: [],
  approved: [],
  ignored: [],
  connectedBrowsers: [],
  wrongBrowser: [],
  ...over,
});

export const helperStatus = (states: HelperStatus["browsers"][number]["state"][] = ["installed", "installed"]): HelperStatus => ({
  appVersion: "0.1.0",
  hostVersion: states.some((s) => s !== "missing") ? "0.1.0" : null,
  browsers: states.map((state, i) => ({ family: i === 0 ? "chromium" : "firefox", state })),
});

export const privacyView = (over: Partial<PrivacyView> = {}): PrivacyView => ({
  helper: helperStatus(),
  pairing: pairingState({ connectedBrowsers: ["firefox"] }),
  hiddenApps: [],
  rules: [],
  projects: [
    { id: 1, name: "Client A" },
    { id: 2, name: "Project B" },
  ],
  neverInclude: [],
  ...over,
});
