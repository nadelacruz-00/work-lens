// The options page: name the profile, mark it work. The pairing token is
// generated once here and never shown: the user approves the profile in
// the WorkLens app instead of copying anything.

import type { ExtensionApi } from "./shim";
import { isToken, loadSettings, MAX_PROFILE_LEN, newToken } from "./settings";

export async function initOptions(
  doc: Document,
  api: ExtensionApi,
  crypto: Pick<Crypto, "getRandomValues">,
): Promise<void> {
  const storage = api.storage.local;
  const form = doc.querySelector("form");
  const name = doc.querySelector<HTMLInputElement>("#profile");
  const work = doc.querySelector<HTMLInputElement>("#work");
  const status = doc.querySelector<HTMLElement>("#status");
  if (!form || !name || !work || !status) throw new Error("worklens: options page markup is incomplete");
  name.maxLength = MAX_PROFILE_LEN;

  const { token } = await storage.get(["token"]);
  if (!isToken(token)) await storage.set({ token: newToken(crypto) });

  const settings = await loadSettings(storage);
  name.value = settings.profile;
  work.checked = settings.work;

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const profile = name.value.trim().slice(0, MAX_PROFILE_LEN);
    if (work.checked && profile === "") {
      status.textContent = "Name this profile before marking it as your work profile.";
      return;
    }
    storage
      .set({ profile, work: work.checked })
      .then(() => {
        name.value = profile;
        status.textContent = work.checked
          ? `Saved. Open WorkLens and approve the profile “${profile}” in Privacy.`
          : "Saved. Nothing is sent to WorkLens from this profile.";
      })
      .catch(() => {
        status.textContent = "Could not save the settings.";
      });
  });
}
