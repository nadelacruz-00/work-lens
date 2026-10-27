import { useState, type Ref } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { addManualTask } from "../ipc/commands";
import type { CommandError } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

type Field = "task" | "minutes";

/** The inline line of each field; core's `validation` copy is these same strings. */
const LINES: Record<Field, string> = {
  task: copy.live.offline.nameRequired,
  minutes: copy.live.offline.minutesRange,
};
const fieldOf = (message: string): Field => (message === LINES.task ? "task" : "minutes");

/** Adds a task done away from the computer, placed today starting now. Errors show inline, never in a modal. */
export function OfflineTaskCard({ titleRef, onAdded }: { titleRef?: Ref<HTMLInputElement>; onAdded?: () => void }) {
  const command = useCommand();
  const toast = useToast();
  const [task, setTask] = useState("");
  const [minutes, setMinutes] = useState("");
  const [error, setError] = useState<{ field: Field; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    if (busy) return;
    const name = task.trim();
    const n = minutes.trim();
    if (name === "") return setError({ field: "task", text: LINES.task });
    const count = /^\d+$/.test(n) ? Number(n) : Number.NaN;
    if (!(count >= 1 && count <= 1440)) return setError({ field: "minutes", text: LINES.minutes });
    setError(null);
    setBusy(true);
    try {
      const id = await command(addManualTask(name, count));
      if (id !== undefined) {
        toast.push(copy.live.offline.added);
        setTask("");
        setMinutes("");
        onAdded?.();
      }
    } catch (e) {
      const text = (e as Partial<CommandError> | null)?.message ?? copy.commandErrors.validation;
      setError({ field: fieldOf(text), text });
    } finally {
      setBusy(false);
    }
  };

  return (
    <SurfaceCard title={copy.live.offline.title}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
        noValidate
      >
        <TextField
          label={copy.live.offline.task}
          value={task}
          onChange={(v) => {
            setTask(v);
            setError((e) => (e?.field === "task" ? null : e));
          }}
          maxLength={200}
          ref={titleRef}
          error={error?.field === "task" ? error.text : undefined}
        />
        <TextField
          label={copy.live.offline.minutes}
          value={minutes}
          onChange={(v) => {
            setMinutes(v);
            setError((e) => (e?.field === "minutes" ? null : e));
          }}
          inputMode="numeric"
          error={error?.field === "minutes" ? error.text : undefined}
        />
        <PillButton variant="secondary" type="submit" disabled={busy}>
          {copy.live.offline.add}
        </PillButton>
      </form>
    </SurfaceCard>
  );
}
