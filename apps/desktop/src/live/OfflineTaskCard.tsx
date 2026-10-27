import { useState, type Ref } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { addManualTask } from "../ipc/commands";
import type { CommandError } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

type Field = "task" | "minutes";

/** Adds a task done away from the computer, placed today starting now. Errors show inline, never in a modal. */
export function OfflineTaskCard({ titleRef }: { titleRef?: Ref<HTMLInputElement> }) {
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
    if (name === "") return setError({ field: "task", text: copy.live.offline.nameRequired });
    const count = /^\d+$/.test(n) ? Number(n) : Number.NaN;
    if (!(count >= 1 && count <= 1440)) return setError({ field: "minutes", text: copy.live.offline.minutesRange });
    setError(null);
    setBusy(true);
    try {
      const id = await command(addManualTask(name, count));
      if (id !== undefined) {
        toast.push(copy.live.offline.added);
        setTask("");
        setMinutes("");
      }
    } catch (e) {
      const text = (e as Partial<CommandError> | null)?.message ?? copy.commandErrors.validation;
      setError({ field: text === copy.live.offline.nameRequired ? "task" : "minutes", text });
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
          onChange={setTask}
          maxLength={200}
          ref={titleRef}
          error={error?.field === "task" ? error.text : undefined}
        />
        <TextField
          label={copy.live.offline.minutes}
          value={minutes}
          onChange={setMinutes}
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
