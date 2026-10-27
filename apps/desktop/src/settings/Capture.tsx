import { useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { getCaptureSettings, setCaptureSettings } from "../ipc/commands";
import type { CaptureSettingsView, CommandError, CommandErrorCode } from "../ipc/types";
import { useToast } from "../notices/NoticeHost";

const c = copy.settings.capture;

type Field = "scale" | "quality" | "periodS" | "idleMinutes";
const BOUNDS: Record<Field, { min: number; max: number; error: string }> = {
  scale: { min: 10, max: 100, error: c.errors.scale },
  quality: { min: 30, max: 95, error: c.errors.quality },
  periodS: { min: 30, max: 300, error: c.errors.period },
  idleMinutes: { min: 1, max: 30, error: c.errors.idle },
};

/** The inline error for `text` (empty, not a whole number or out of range), or undefined when it is in range. */
function check(field: Field, text: string): string | undefined {
  const { min, max, error } = BOUNDS[field];
  const n = Number(text);
  return text.trim() !== "" && Number.isInteger(n) && n >= min && n <= max ? undefined : error;
}

/** Frame scale, JPEG quality, cadence and the idle threshold (the extension's). */
export function Capture() {
  const toast = useToast();
  const [loaded, setLoaded] = useState<CaptureSettingsView | null>(null);
  const [text, setText] = useState<Record<Field, string>>({ scale: "", quality: "", periodS: "", idleMinutes: "" });
  const [errors, setErrors] = useState<Partial<Record<Field, string>>>({});
  const [busy, setBusy] = useState(false);
  const [loadFailed, setLoadFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);

  const show = (v: CaptureSettingsView) => {
    setLoaded(v);
    setText({
      scale: String(v.scale),
      quality: String(v.quality),
      periodS: String(v.periodS),
      idleMinutes: v.idleMinutes === null ? "" : String(v.idleMinutes),
    });
    setErrors({});
  };

  useEffect(() => {
    let active = true;
    setLoadFailed(false);
    getCaptureSettings()
      .then((v) => active && show(v))
      .catch(() => active && setLoadFailed(true));
    return () => {
      active = false;
    };
  }, [attempt]);

  if (!loaded) {
    return loadFailed ? (
      <div className="flex flex-wrap items-center gap-3 text-sm text-text">
        <span>{c.loadFailed}</span>
        <PillButton variant="quiet" className="h-8 px-3" onClick={() => setAttempt((n) => n + 1)}>
          {c.reload}
        </PillButton>
      </div>
    ) : null;
  }
  const idleAvailable = loaded.idleMinutes !== null;

  const save = async () => {
    if (busy) return;
    const fields: Field[] = idleAvailable ? ["scale", "quality", "periodS", "idleMinutes"] : ["scale", "quality", "periodS"];
    const found: Partial<Record<Field, string>> = {};
    for (const f of fields) {
      const e = check(f, text[f]);
      if (e) found[f] = e;
    }
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setBusy(true);
    const request = {
      scale: Number(text.scale),
      quality: Number(text.quality),
      periodS: Number(text.periodS),
      idleMinutes: idleAvailable ? Number(text.idleMinutes) : null,
    };
    try {
      show(await setCaptureSettings(request));
      toast.push(c.saved);
    } catch (e) {
      const err = e as Partial<CommandError> | null;
      if (err?.code === "validation") {
        // Core's inline copy; it doesn't say which field, so match it to one.
        const message = err.message ?? copy.commandErrors.validation;
        const field = (Object.keys(BOUNDS) as Field[]).find((f) => BOUNDS[f].error === message);
        setErrors({ [field ?? "scale"]: message });
      } else if (err?.code === "platform") {
        // The settings were stored before the extension refused the idle threshold.
        toast.push(c.partial);
        await getCaptureSettings().then(show, () => undefined);
      } else {
        const known = err?.code !== undefined && Object.hasOwn(copy.commandErrors, err.code);
        toast.push(copy.commandErrors[known ? (err!.code as CommandErrorCode) : "internal"]);
      }
    } finally {
      setBusy(false);
    }
  };

  const input = (field: Field, label: string, unit: string, disabled = false) => (
    <div className="flex items-end gap-2">
      <TextField
        label={label}
        inputMode="numeric"
        className="w-28"
        value={text[field]}
        disabled={disabled}
        error={errors[field]}
        onChange={(v) => {
          setText((t) => ({ ...t, [field]: v }));
          setErrors((er) => ({ ...er, [field]: undefined }));
        }}
      />
      <span className="pb-2 text-sm text-muted">{unit}</span>
    </div>
  );

  return (
    <div className="flex min-w-0 flex-col gap-4">
      {input("scale", c.scale, c.scaleUnit)}
      {input("quality", c.quality, "")}
      {input("periodS", c.period, c.periodUnit)}
      <p className="text-sm text-muted">{c.nextStart}</p>
      <div className="flex flex-col gap-1">
        {input("idleMinutes", c.idle, c.idleUnit, !idleAvailable)}
        {!idleAvailable && <p className="text-sm text-muted">{c.needsExtension}</p>}
      </div>
      <PillButton variant="secondary" disabled={busy} className="self-start" onClick={() => void save()}>
        {c.save}
      </PillButton>
    </div>
  );
}
