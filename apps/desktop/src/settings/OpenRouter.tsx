import { useId, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { fill } from "../format";
import { setApiKey, setModels, testKey } from "../ipc/commands";
import type { CommandError, KeyTest } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";
import { useOpenRouter } from "../state/openrouter";

const c = copy.settings.openrouter;
const usd = (n: number) => n.toFixed(2);

function inlineError(e: unknown): string {
  const err = e as Partial<CommandError> | null;
  if (err?.code === "keystore") return c.keystoreLocked;
  if (err?.code === "validation" && err.message) return err.message;
  return copy.commandErrors.internal;
}

/** The Test key line: the sage-ink, coral-ink and plain lines of the state matrix. */
export function KeyLine({ test, onRetry }: { test: KeyTest; onRetry: () => void }) {
  if (test.result === "works") {
    const text =
      test.limitUsd === null
        ? c.worksNoLimit
        : fill(c.worksLimit, { usage: usd(test.usageUsd), limit: usd(test.limitUsd) });
    return (
      <p role="status" className="text-sm text-sage-ink">
        {text}
      </p>
    );
  }
  if (test.result === "rejected") {
    return (
      <p role="status" className="text-sm text-coral-ink">
        {c.rejected}
      </p>
    );
  }
  return (
    <div role="status" className="flex flex-wrap items-center gap-3 text-sm text-text">
      <span>{c.unreachable}</span>
      <PillButton variant="quiet" className="h-8 px-3" onClick={onRetry}>
        {c.retry}
      </PillButton>
    </div>
  );
}

/** API key (never shown once stored), Test key, model and fallback models. */
export function OpenRouter() {
  const command = useCommand();
  const toast = useToast();
  const id = useId();
  const { view, failed, reload, publish } = useOpenRouter();
  const [replacing, setReplacing] = useState(false);
  const [key, setKey] = useState("");
  const [keyError, setKeyError] = useState<string | undefined>();
  const [saving, setSaving] = useState(false);
  const [test, setTest] = useState<KeyTest | null>(null);
  const [testing, setTesting] = useState(false);
  const [draft, setDraft] = useState<{ model: string; fallbacks: string } | null>(null);
  const [modelError, setModelError] = useState<string | undefined>();

  if (!view) {
    return failed ? (
      <div className="flex flex-wrap items-center gap-3 text-sm text-text">
        <span>{c.loadFailed}</span>
        <PillButton variant="quiet" className="h-8 px-3" onClick={reload}>
          {c.reload}
        </PillButton>
      </div>
    ) : null;
  }
  const fields = draft ?? { model: view.model, fallbacks: view.fallbackModels.join(", ") };
  const showField = !view.hasKey || replacing;

  const saveKey = async () => {
    if (saving) return;
    setSaving(true);
    setKeyError(undefined);
    try {
      const next = await setApiKey(key);
      setKey("");
      setReplacing(false);
      setTest(null);
      publish(next);
      toast.push(c.keyToast);
    } catch (e) {
      setKeyError(inlineError(e));
    } finally {
      setSaving(false);
    }
  };

  const runTest = async () => {
    if (testing) return;
    setTesting(true);
    try {
      const result = await command(testKey());
      if (result) setTest(result);
    } catch {
      // A validation error cannot come from this command.
    } finally {
      setTesting(false);
    }
  };

  const saveModels = async () => {
    setModelError(undefined);
    try {
      const next = await command(
        setModels(
          fields.model,
          fields.fallbacks.split(","),
        ),
      );
      if (next) {
        setDraft(null);
        publish(next);
        toast.push(c.saved);
      }
    } catch (e) {
      setModelError(inlineError(e));
    }
  };

  return (
    <div className="flex min-w-0 flex-col gap-5">
      <div className="flex min-w-0 flex-col gap-2">
        {showField ? (
          <div className="flex flex-wrap items-end gap-3">
            <div className="min-w-0 flex-1">
              <TextField
                label={c.keyLabel}
                type="password"
                autoComplete="off"
                spellCheck={false}
                placeholder={c.keyPlaceholder}
                value={key}
                error={keyError}
                onChange={(v) => {
                  setKey(v);
                  setKeyError(undefined);
                }}
              />
            </div>
            <PillButton variant="secondary" disabled={saving} onClick={() => void saveKey()}>
              {c.saveKey}
            </PillButton>
            {replacing && (
              <PillButton variant="quiet" onClick={() => (setReplacing(false), setKey(""), setKeyError(undefined))}>
                {c.cancel}
              </PillButton>
            )}
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-3">
            <span className="text-sm font-semibold text-text">{c.keyLabel}</span>
            <span className="text-sm text-muted">{c.keySaved}</span>
            <PillButton variant="quiet" onClick={() => setReplacing(true)}>
              {c.replace}
            </PillButton>
            <PillButton variant="secondary" disabled={testing} onClick={() => void runTest()}>
              {testing ? c.testing : c.testKey}
            </PillButton>
          </div>
        )}
        {test && !showField && <KeyLine test={test} onRetry={() => void runTest()} />}
      </div>

      <div className="flex min-w-0 flex-col gap-3">
        <div className="flex flex-col gap-1">
          <TextField
            label={c.model}
            value={fields.model}
            aria-describedby={`${id}-model-hint`}
            error={modelError}
            onChange={(v) => {
              setDraft({ ...fields, model: v });
              setModelError(undefined);
            }}
          />
          <p id={`${id}-model-hint`} className="text-sm text-muted">
            {c.modelHint}
          </p>
        </div>
        <div className="flex flex-col gap-1">
          <TextField
            label={c.fallbacks}
            value={fields.fallbacks}
            aria-describedby={`${id}-fallbacks-hint`}
            onChange={(v) => setDraft({ ...fields, fallbacks: v })}
          />
          <p id={`${id}-fallbacks-hint`} className="text-sm text-muted">
            {c.fallbacksHint}
          </p>
        </div>
        <PillButton variant="secondary" className="self-start" onClick={() => void saveModels()}>
          {c.saveModels}
        </PillButton>
      </div>
    </div>
  );
}
