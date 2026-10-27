import { EmptyState } from "../components/EmptyState";
import { useId, useState } from "react";
import { CircularCheckbox } from "../components/primitives/CircularCheckbox";
import { PillButton } from "../components/primitives/PillButton";
import { Segmented } from "../components/primitives/Segmented";
import { TextField } from "../components/primitives/TextField";
import { copy } from "../copy";
import { fill } from "../format";
import { addRule, deleteRule } from "../ipc/commands";
import type { CommandError, ProjectChoice, ProjectRef, RuleKind, RuleRowView } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

type Field = "pattern" | "project";
type PlainMode = "substring" | "glob";

const r = copy.privacy.rules;
/** Core's copy for a project-name refusal; any other `validation` message belongs to the pattern. */
const PROJECT_LINES: string[] = [r.errors.nameProject, r.errors.nameTooLong, r.errors.chooseProject];

/** A pattern cut for a button's accessible name (60 characters, then an ellipsis). */
const short = (pattern: string): string => {
  const chars = [...pattern];
  return chars.length > 60 ? `${chars.slice(0, 60).join("")}\u2026` : pattern;
};

const KIND_LABEL: Record<RuleKind, string> = { url: r.kind.url, title: r.kind.title, app: r.kind.app };
const MODE_LABEL: Record<RuleRowView["mode"], string> = {
  substring: r.mode.substring,
  glob: r.mode.glob,
  regex: r.mode.regex,
};

/**
 * Project rules: each row "pattern · kind · mode · project" with Delete, and
 * the add form. Substring or Glob by default; a regular expression is
 * opt-in. Errors show inline under their field.
 */
export function RulesEditor({
  rules,
  projects,
  onChanged,
}: {
  rules: RuleRowView[];
  projects: ProjectRef[];
  onChanged: () => void;
}) {
  const command = useCommand();
  const toast = useToast();
  const selectId = useId();
  const [pattern, setPattern] = useState("");
  const [kind, setKind] = useState<RuleKind>("title");
  const [regex, setRegex] = useState(false);
  const [mode, setMode] = useState<PlainMode>("substring");
  const [project, setProject] = useState<string>(projects[0] ? String(projects[0].id) : "new");
  const [newName, setNewName] = useState("");
  const [error, setError] = useState<{ field: Field; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  // A project that went away (or none yet) falls back to a new one.
  const selected = project === "new" || projects.some((p) => String(p.id) === project) ? project : "new";

  const submit = async () => {
    if (busy) return;
    if (pattern.trim() === "") return setError({ field: "pattern", text: r.errors.pattern });
    const choice: ProjectChoice = selected === "new" ? { new: newName } : { existing: Number(selected) };
    setError(null);
    setBusy(true);
    try {
      const row = await command(addRule(pattern, kind, regex ? "regex" : mode, choice));
      if (row) {
        toast.push(r.saved);
        setPattern("");
        setNewName("");
        setProject(String(row.projectId));
        onChanged();
      }
    } catch (e) {
      const text = (e as Partial<CommandError> | null)?.message ?? copy.commandErrors.validation;
      setError({ field: PROJECT_LINES.includes(text) ? "project" : "pattern", text });
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: number) => {
    if (busy) return;
    setBusy(true);
    try {
      const done = await command(deleteRule(id).then(() => true));
      if (done) onChanged();
    } finally {
      setBusy(false);
    }
  };

  const projectError = error?.field === "project" ? error.text : undefined;

  return (
    <div className="flex min-w-0 flex-col gap-4">
      {rules.length === 0 ? (
        <EmptyState variant="line" headline={r.empty} />
      ) : (
        <ul className="flex min-w-0 flex-col divide-y divide-hairline">
          {rules.map((rule) => (
            <li key={rule.id} className="flex min-w-0 items-center gap-3 py-1 text-sm">
              <span className="min-w-0 flex-1 truncate font-mono text-text" title={rule.pattern}>
                {rule.pattern}
              </span>
              <span className="min-w-0 max-w-[45%] shrink-0 truncate text-muted">
                {fill(r.meta, { kind: KIND_LABEL[rule.kind], mode: MODE_LABEL[rule.mode], project: rule.project })}
              </span>
              <PillButton
                variant="quiet"
                className="shrink-0"
                aria-label={fill(r.removeLabel, { pattern: short(rule.pattern) })}
                disabled={busy}
                onClick={() => void remove(rule.id)}
              >
                {r.remove}
              </PillButton>
            </li>
          ))}
        </ul>
      )}
      <form
        className="flex min-w-0 flex-col gap-3"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <TextField
          label={r.pattern}
          value={pattern}
          maxLength={1024}
          onChange={(v) => {
            setPattern(v);
            setError((cur) => (cur?.field === "pattern" ? null : cur));
          }}
          error={error?.field === "pattern" ? error.text : undefined}
        />
        <div className="flex flex-wrap items-center gap-4">
          <Segmented
            label={r.kind.label}
            value={kind}
            onChange={setKind}
            options={[
              { value: "url", label: r.kind.url },
              { value: "title", label: r.kind.title },
              { value: "app", label: r.kind.app },
            ]}
          />
          {!regex && (
            <Segmented
              label={r.mode.label}
              value={mode}
              onChange={setMode}
              options={[
                { value: "substring", label: r.mode.substring },
                { value: "glob", label: r.mode.glob },
              ]}
            />
          )}
          <span className="inline-flex items-center gap-2 text-sm text-text">
            <CircularCheckbox checked={regex} onChange={setRegex} label={r.regex} />
            <span aria-hidden="true">{r.regex}</span>
          </span>
        </div>
        <div className="flex flex-col gap-1">
          <label htmlFor={selectId} className="text-sm font-semibold text-text">
            {r.project}
          </label>
          <select
            id={selectId}
            value={selected}
            onChange={(e) => {
              setProject(e.target.value);
              setError((cur) => (cur?.field === "project" ? null : cur));
            }}
            aria-invalid={projectError && selected !== "new" ? true : undefined}
            className="wl-focus h-10 rounded-input border border-muted bg-surface px-3 text-sm text-text"
          >
            {projects.map((p) => (
              <option key={p.id} value={String(p.id)}>
                {p.name}
              </option>
            ))}
            <option value="new">{r.newProject}</option>
          </select>
          {projectError && selected !== "new" && <p className="text-sm text-coral-ink">{projectError}</p>}
        </div>
        {selected === "new" && (
          <TextField
            label={r.projectName}
            value={newName}
            maxLength={80}
            onChange={(v) => {
              setNewName(v);
              setError((cur) => (cur?.field === "project" ? null : cur));
            }}
            error={projectError}
          />
        )}
        <PillButton variant="secondary" type="submit" disabled={busy} className="self-start">
          {r.add}
        </PillButton>
      </form>
    </div>
  );
}
