// The options page: name the profile, mark it work. The pairing token is
// generated once here and never shown: the user approves the profile in
// the WorkLens app instead of copying anything. Reset pairing replaces the
// token (after a revoke in the app), so the profile asks to pair again.

import type { ExtensionApi } from "./shim";
import { ensureToken, loadSettings, MAX_PROFILE_LEN, newToken } from "./settings";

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
  const reset = doc.querySelector<HTMLButtonElement>("#reset");
  if (!form || !name || !work || !status || !reset) throw new Error("worklens: options page markup is incomplete");
  name.maxLength = MAX_PROFILE_LEN;

  await ensureToken(storage, crypto);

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

  reset.addEventListener("click", () => {
    storage
      .set({ token: newToken(crypto) })
      .then(() => loadSettings(storage))
      .then((saved) => {
        status.textContent = saved.profile
          ? `Pairing reset. Open WorkLens and approve the profile “${saved.profile}” in Privacy again; approving replaces the old pairing.`
          : "Pairing reset. Name this profile and mark it as work to pair it.";
      })
      .catch(() => {
        status.textContent = "Could not reset the pairing.";
      });
  });
}
