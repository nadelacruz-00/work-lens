import type { ReactNode } from "react";
import { copy } from "../copy";
import type { SettingsAnchor } from "../layout/nav";
import { BrowserHelper } from "./BrowserHelper";
import { Capture } from "./Capture";
import { Diagnostics } from "./Diagnostics";
import { OpenRouter } from "./OpenRouter";
import { ShowSetupChecklist } from "./ShowSetupChecklist";

/** The titles and DOM ids (`settings-<anchor>`) are the shell's; each section owns its body. */
export const settingsSections: Record<SettingsAnchor, { title: string; body: ReactNode }> = {
  openrouter: {
    title: copy.shell.settingsSections.openrouter,
    body: (
      <div className="flex flex-col gap-4">
        <OpenRouter />
        <ShowSetupChecklist />
      </div>
    ),
  },
  "browser-helper": { title: copy.shell.settingsSections["browser-helper"], body: <BrowserHelper /> },
  capture: { title: copy.shell.settingsSections.capture, body: <Capture /> },
  diagnostics: { title: copy.shell.settingsSections.diagnostics, body: <Diagnostics /> },
};
