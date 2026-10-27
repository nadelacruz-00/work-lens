import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectRef, RuleRowView } from "../ipc/types";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { RulesEditor } from "./RulesEditor";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);
const projects: ProjectRef[] = [
  { id: 1, name: "Client A" },
  { id: 2, name: "Project B" },
];
const rule: RuleRowView = {
  id: 5,
  pattern: "tracker.example.com",
  kind: "url",
  mode: "substring",
  projectId: 1,
  project: "Client A",
};

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

async function mount(rules: RuleRowView[], list: ProjectRef[] = projects, onChanged = vi.fn()) {
  render(
    <NoticeHost>
      <RulesEditor rules={rules} projects={list} onChanged={onChanged} />
    </NoticeHost>,
  );
  await flush();
  return onChanged;
}

const pattern = () => screen.getByLabelText("Pattern");
const add = () => screen.getByRole("button", { name: "Add rule" });

describe("RulesEditor", () => {
  it("empty rules copy", async () => {
    await mount([]);
    expect(
      screen.getByText(
        "No project rules yet. Drag unassigned time onto a project in the Report Studio and a rule is written for you.",
      ),
    ).toBeInTheDocument();
  });

  it("lists rules as pattern, kind, mode and project, with delete", async () => {
    bridge.handle("delete_rule", () => undefined);
    const onChanged = await mount([rule]);
    const row = screen.getByRole("listitem");
    expect(row.textContent).toContain("tracker.example.com");
    expect(row.textContent).toContain("URL · Substring · Client A");
    fireEvent.click(within(row).getByRole("button", { name: "Delete rule tracker.example.com" }));
    await flush();
    expect(calls("delete_rule")).toEqual([{ cmd: "delete_rule", args: { id: 5 } }]);
    expect(onChanged).toHaveBeenCalled();
  });

  it("rule form: regex opt-in, inline error, new project", async () => {
    let answer: unknown = rule;
    bridge.handle("add_rule", () => {
      if (answer instanceof Error) throw answer;
      if (typeof answer === "object" && answer && "code" in answer) throw answer;
      return answer;
    });
    const onChanged = await mount([]);

    // Substring by default; regex is opt-in and hides the Substring/Glob choice.
    const modes = screen.getByRole("radiogroup", { name: "Matching" });
    expect(within(modes).getByRole("radio", { name: "Substring" })).toHaveAttribute("aria-checked", "true");
    const regex = screen.getByRole("checkbox", { name: "Use a regular expression" });
    expect(regex).toHaveAttribute("aria-checked", "false");

    // Empty pattern: inline, nothing sent.
    fireEvent.click(add());
    await flush();
    expect(screen.getByText("Enter a pattern")).toBeInTheDocument();
    expect(calls("add_rule")).toEqual([]);

    // Core's regex error shows inline under the pattern.
    fireEvent.change(pattern(), { target: { value: "(unclosed" } });
    expect(screen.queryByText("Enter a pattern")).toBeNull();
    fireEvent.click(regex);
    expect(screen.queryByRole("radiogroup", { name: "Matching" })).toBeNull();
    answer = { code: "validation", message: "Invalid regex: unclosed group" };
    fireEvent.click(add());
    await flush();
    expect(calls("add_rule")[0]?.args).toEqual({
      pattern: "(unclosed",
      kind: "title",
      mode: "regex",
      project: { existing: 1 },
    });
    const err = screen.getByText("Invalid regex: unclosed group");
    expect(pattern().getAttribute("aria-describedby")).toBe(err.id);

    // A new project, Glob, URL: the name goes with the rule.
    fireEvent.click(regex);
    fireEvent.click(screen.getByRole("radio", { name: "Glob" }));
    fireEvent.click(screen.getByRole("radio", { name: "URL" }));
    fireEvent.change(pattern(), { target: { value: "*.example.com/*" } });
    fireEvent.change(screen.getByLabelText("Project"), { target: { value: "new" } });
    const name = screen.getByLabelText("Project name");
    answer = { code: "validation", message: "Name the project" };
    fireEvent.click(add());
    await flush();
    expect(screen.getByText("Name the project").id).toBe(name.getAttribute("aria-describedby"));
    fireEvent.change(name, { target: { value: "Example Corp" } });
    answer = { ...rule, pattern: "*.example.com/*", mode: "glob", project: "Example Corp", projectId: 3 };
    fireEvent.click(add());
    await flush();
    expect(calls("add_rule").at(-1)?.args).toEqual({
      pattern: "*.example.com/*",
      kind: "url",
      mode: "glob",
      project: { new: "Example Corp" },
    });
    expect(screen.getByText("Rule saved")).toBeInTheDocument();
    expect(onChanged).toHaveBeenCalled();
    expect(pattern()).toHaveValue("");
  });

  it("a long pattern's Delete label is cut to 60 characters", async () => {
    const long = "x".repeat(300);
    await mount([{ ...rule, pattern: long }]);
    const del = screen.getByRole("button", { name: `Delete rule ${"x".repeat(60)}\u2026` });
    expect(del).toBeInTheDocument();
  });

  it("with no projects yet the form asks for a new one", async () => {
    await mount([], []);
    expect(screen.getByLabelText("Project")).toHaveValue("new");
    expect(screen.getByLabelText("Project name")).toBeInTheDocument();
  });
});
