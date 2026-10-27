import type { ConditionId } from "../ipc/types";

export type Primitive = "status" | "toast" | "modal" | "inline" | "feed" | "gtk" | "none";

export interface Section2Row {
  error: string;
  primitive: Primitive;
  condition?: ConditionId;
}

/** One row per Error & Rescue Map class: the one primitive its USER SEES cell uses. */
export const SECTION2_ROWS: Section2Row[] = [
  { error: "ExtensionGone", primitive: "status", condition: "extension" },
  { error: "BadSignal", primitive: "none" },
  { error: "NotPaired", primitive: "status", condition: "extension" },
  { error: "NoFocus / Hidden", primitive: "none" },
  { error: "AccessDenied", primitive: "status", condition: "extension" },
  { error: "ExtensionTooOld", primitive: "status", condition: "extension" },
  { error: "KeystoreError::Unavailable", primitive: "status", condition: "keystore_locked" },
  { error: "CaptureError::Decode", primitive: "none" },
  { error: "CapReached", primitive: "status", condition: "capture_cap" },
  { error: "MemoryCap", primitive: "status", condition: "frames_waiting" },
  { error: "StoreError::Crypto", primitive: "status", condition: "frames_lost" },
  { error: "StoreError::Io (disk full)", primitive: "status", condition: "disk_full" },
  { error: "StoreError::Busy", primitive: "none" },
  { error: "SchemaTooNew", primitive: "gtk" },
  { error: "Migration", primitive: "gtk" },
  { error: "Timeout / Server / RateLimited", primitive: "status", condition: "frames_waiting" },
  { error: "Unauthorized (401)", primitive: "status", condition: "api_key" },
  { error: "NoCredits (402)", primitive: "status", condition: "credits_exhausted" },
  { error: "ModelUnavailable (404)", primitive: "feed" },
  { error: "BadJson", primitive: "none" },
  { error: "Refusal / Empty", primitive: "feed" },
  { error: "BadIndices", primitive: "none" },
  { error: "GateDenied", primitive: "feed" },
  { error: "HostError::BadFrame", primitive: "none" },
  { error: "HostError::AppAbsent / BufferFull", primitive: "inline" },
  { error: "IpcError::StaleSocket", primitive: "none" },
  { error: "ClipboardError", primitive: "inline" },
  { error: "TrayError::NoHost", primitive: "status", condition: "extension" },
  { error: "catch-all (command boundary)", primitive: "toast" },
];
