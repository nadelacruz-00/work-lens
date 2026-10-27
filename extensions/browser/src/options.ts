// Options page entry.

import { initOptions } from "./options-page";
import { getExtensionApi } from "./shim";

initOptions(document, getExtensionApi(), crypto).catch((err: unknown) => {
  console.warn("worklens: options page failed:", err instanceof Error ? err.message : typeof err);
});
