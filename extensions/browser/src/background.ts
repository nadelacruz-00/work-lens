// Background entry: a service worker in Chromium, an event page
// (background.scripts) in Firefox and Zen. Listeners are registered
// synchronously at top level so a woken worker receives the waking event.

import { createAgent } from "./agent";
import { getExtensionApi } from "./shim";

export const agent = createAgent(getExtensionApi());
