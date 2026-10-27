import type { ReactNode } from "react";
import { copy } from "../copy";
import type { SettingsAnchor } from "../layout/nav";

const placeholder = <p className="text-sm text-muted">{copy.shell.settings.placeholder}</p>;

/** S6b replaces each placeholder body; the titles and DOM ids (`settings-<anchor>`) stay. */
export const settingsSections: Record<SettingsAnchor, { title: string; body: ReactNode }> = {
  openrouter: { title: copy.shell.settingsSections.openrouter, body: placeholder },
  "browser-helper": { title: copy.shell.settingsSections["browser-helper"], body: placeholder },
  capture: { title: copy.shell.settingsSections.capture, body: placeholder },
  diagnostics: { title: copy.shell.settingsSections.diagnostics, body: placeholder },
};
