import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  type FocusEvent,
  type ReactNode,
} from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { subscribe } from "../ipc/bridge";
import { dismissNotice, getNotices, noticeAction, openLink } from "../ipc/commands";
import type { CommandError, CommandErrorCode, ConditionId, LinkId, NoticeChange } from "../ipc/types";
import { conditionView, type ConditionAction } from "./conditions";
import { initialNoticeState, noticeReducer, topCondition, type ModalRequest } from "./reducer";

const TOAST_MS = 4000;
const SNAPSHOT_ATTEMPTS = 3;
const SNAPSHOT_BACKOFF_MS = 250;

interface Notices {
  toast(text: string): void;
  confirm(request: Omit<ModalRequest, "id">): Promise<boolean>;
}
const NoticeContext = createContext<Notices | null>(null);

function useNotices(): Notices {
  const ctx = useContext(NoticeContext);
  if (!ctx) throw new Error("useToast, useModal and useCommand need a NoticeHost");
  return ctx;
}

export function useToast(): { push(text: string): void } {
  const { toast } = useNotices();
  return useMemo(() => ({ push: toast }), [toast]);
}

export function useModal(): { confirm(request: Omit<ModalRequest, "id">): Promise<boolean> } {
  const { confirm } = useNotices();
  return useMemo(() => ({ confirm }), [confirm]);
}

/** "{message} ({code})" from copy, never from the raw error text. */
function failureText(e: unknown): string {
  const code = (e as Partial<CommandError> | null)?.code;
  const known = code !== undefined && Object.hasOwn(copy.commandErrors, code);
  const key: CommandErrorCode = known ? code : "internal";
  return `${copy.commandErrors[key]} (${key})`;
}

/**
 * Section 2's catch-all: a rejected command toasts "{message} ({code})".
 * `invalid_transition` is ignored (the UI already disables it); `validation`
 * is rethrown for the field to show inline.
 */
export function useCommand(): <T>(p: Promise<T>) => Promise<T | undefined> {
  const { toast } = useNotices();
  return useCallback(
    async <T,>(p: Promise<T>): Promise<T | undefined> => {
      try {
        return await p;
      } catch (e) {
        const code = (e as Partial<CommandError> | null)?.code;
        if (code === "invalid_transition") return undefined;
        if (code === "validation") throw e;
        toast(failureText(e));
        return undefined;
      }
    },
    [toast],
  );
}

export function NoticeHost(props: {
  children: ReactNode;
  /** Shell navigation for the bar's "Open Settings" action; `target` is the section. */
  onOpenSettings?: (target: string) => void;
  /** Shell navigation for the bar's "Raise cap" action. */
  onGoCosts?: () => void;
}) {
  const { children, onOpenSettings, onGoCosts } = props;
  const [state, dispatch] = useReducer(noticeReducer, initialNoticeState);
  const nextId = useRef(1);
  const resolvers = useRef(new Map<number, (v: boolean) => void>());
  // Who had focus when confirm() was called, recorded before `inert` can blur it.
  const openers = useRef(new Map<number, HTMLElement | null>());
  // The element focused before the first of a run of queued modals, and how many are open.
  // A later modal's own opener is inside the earlier one and is gone when it closes.
  const base = useRef<HTMLElement | null>(null);
  const depth = useRef(0);
  const timers = useRef(new Set<ReturnType<typeof setTimeout>>());

  const toast = useCallback((text: string) => {
    const id = nextId.current++;
    dispatch({ type: "toast", id, text });
    const t = setTimeout(() => {
      timers.current.delete(t);
      dispatch({ type: "toastExpired", id });
    }, TOAST_MS);
    timers.current.add(t);
  }, []);

  const confirm = useCallback((request: Omit<ModalRequest, "id">) => {
    const id = nextId.current++;
    const active = document.activeElement;
    const opener = active instanceof HTMLElement && active !== document.body ? active : null;
    openers.current.set(id, opener);
    if (depth.current === 0) base.current = opener;
    depth.current++;
    return new Promise<boolean>((resolve) => {
      resolvers.current.set(id, resolve);
      dispatch({ type: "modalOpen", request: { ...request, id } });
    });
  }, []);

  const closeModal = useCallback((id: number, result: boolean) => {
    resolvers.current.get(id)?.(result);
    resolvers.current.delete(id);
    openers.current.delete(id);
    depth.current = Math.max(0, depth.current - 1);
    dispatch({ type: "modalClose", id });
  }, []);

  // Subscribe first, then ask for the snapshot (R16); the reducer converges.
  // A failed step is retried with a short backoff; the last failure toasts.
  useEffect(() => {
    let active = true;
    const unlisten = new Map<string, () => void>();
    let retry: ReturnType<typeof setTimeout> | undefined;
    const listen = async <T,>(event: string, handler: (p: T) => void) => {
      if (unlisten.has(event)) return;
      const un = await subscribe<T>(event, handler);
      if (active) unlisten.set(event, un);
      else un();
    };
    const attempt = async (n: number) => {
      try {
        await listen<NoticeChange>("notice", (change) => {
          if (active) dispatch({ type: "notice", change });
        });
        if (!active) return;
        await listen<string>("toast", (text) => {
          if (active) toast(text);
        });
        if (!active) return;
        const snapshot = await getNotices();
        if (active) dispatch({ type: "snapshot", snapshot });
      } catch (e) {
        if (!active) return;
        if (n >= SNAPSHOT_ATTEMPTS) toast(failureText(e));
        else retry = setTimeout(() => void attempt(n + 1), SNAPSHOT_BACKOFF_MS * n);
      }
    };
    void attempt(1);
    return () => {
      active = false;
      clearTimeout(retry);
      for (const un of unlisten.values()) un();
      unlisten.clear();
    };
  }, [toast]);

  useEffect(() => {
    const pending = timers.current;
    const waiting = resolvers.current;
    return () => {
      for (const t of pending) clearTimeout(t);
      pending.clear();
      for (const resolve of waiting.values()) resolve(false);
      waiting.clear();
    };
  }, []);

  const ctx = useMemo(() => ({ toast, confirm }), [toast, confirm]);
  const top = topCondition(state);
  const view = top ? conditionView(top.id, top.payload) : null;
  const modal = state.modals[0];

  return (
    <NoticeContext.Provider value={ctx}>
      <div inert={modal !== undefined} className="flex h-screen flex-col">
        <div role="status" aria-live="polite" data-status-bar className="order-2 shrink-0">
          {top && view && (
            <StatusBar id={top.id} view={view} onOpenSettings={onOpenSettings} onGoCosts={onGoCosts} />
          )}
        </div>
        {children}
      </div>
      <div
        role="region"
        aria-label={copy.notices.regionLabel}
        aria-live="polite"
        className="pointer-events-none fixed bottom-6 left-6 z-40 flex flex-col gap-2"
      >
        {state.toasts.map((t) => (
          <div
            key={t.id}
            className="wl-toast-in pointer-events-auto rounded-input border border-hairline bg-surface px-4 py-3 text-sm text-text shadow-float"
          >
            {t.text}
          </div>
        ))}
      </div>
      {modal && <ModalView key={modal.id} request={modal} opener={openers.current.get(modal.id) ?? null} fallback={base} onClose={closeModal} />}
    </NoticeContext.Provider>
  );
}

function StatusBar(props: {
  id: ConditionId;
  view: ReturnType<typeof conditionView>;
  onOpenSettings: ((target: string) => void) | undefined;
  onGoCosts: (() => void) | undefined;
}) {
  const { id, view, onOpenSettings, onGoCosts } = props;
  const command = useCommand();
  // `validation` is rethrown for inline display; the bar has no field, so drop it.
  const quiet = (p: Promise<unknown>) => void command(p).catch(() => undefined);
  const tone = view.tone === "coral" ? "border-coral bg-coral-surface" : "border-marigold bg-marigold-surface";

  const run = (action: ConditionAction) => {
    switch (action.run) {
      case "notice_action":
        return quiet(noticeAction(id));
      case "dismiss":
        return quiet(dismissNotice(id));
      case "open_link":
        return quiet(openLink(action.target as LinkId));
      case "open_settings":
        return onOpenSettings?.(action.target ?? "");
      case "go_costs":
        return onGoCosts?.();
    }
  };

  return (
    <div className={`wl-fade flex w-full items-center gap-4 border-l-4 px-5 py-2 text-sm text-text ${tone}`}>
      <span className="flex-1">{view.text}</span>
      {view.action && (
        <PillButton variant="secondary" className="h-8 px-4" onClick={() => run(view.action!)}>
          {view.action.label}
        </PillButton>
      )}
    </div>
  );
}

const FOCUSABLE = "button, [href], input, select, textarea, [tabindex]:not([tabindex='-1'])";

function ModalView(props: {
  request: ModalRequest;
  opener: HTMLElement | null;
  fallback: { current: HTMLElement | null };
  onClose: (id: number, result: boolean) => void;
}) {
  const { request, opener, fallback, onClose } = props;
  const dialog = useRef<HTMLDivElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const titleId = `wl-modal-${request.id}`;

  // Return focus to whatever opened the modal when it closes.
  useEffect(() => {
    cancel.current?.focus();
    return () => {
      // The opener may be gone (inside an earlier modal, or unmounted): try the
      // first opener of the run, then the main region.
      const target = [opener, fallback.current].find((el) => el?.isConnected) ?? document.querySelector("main");
      target?.focus();
    };
  }, [opener, fallback]);

  // Document-level so Esc and Tab work wherever focus is (e.g. on the body).
  const onClose_ = useRef(onClose);
  onClose_.current = onClose;
  useEffect(() => {
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose_.current(request.id, false);
        return;
      }
      if (e.key !== "Tab") return;
      const items = [...(dialog.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])];
      const first = items[0];
      const last = items[items.length - 1];
      if (!first || !last) return;
      const at = document.activeElement;
      const inside = dialog.current?.contains(at) ?? false;
      if (e.shiftKey && (at === first || !inside)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (at === last || !inside)) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [request.id]);

  const pullFocusBack = (e: FocusEvent) => {
    if (!dialog.current?.contains(e.relatedTarget as Node | null)) cancel.current?.focus();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-text/30"
      onMouseDown={(e) => {
        // A click on the backdrop must not move focus out of the dialog.
        e.preventDefault();
        cancel.current?.focus();
      }}
    >
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onBlur={pullFocusBack}
        onMouseDown={(e) => e.stopPropagation()}
        className="wl-fade w-[min(28rem,calc(100vw-2rem))] rounded-surface border border-hairline bg-surface p-5 shadow-float"
      >
        <h2 id={titleId} className="font-serif text-xl text-text">
          {request.title}
        </h2>
        {request.body && <p className="mt-2 text-sm text-muted">{request.body}</p>}
        <div className="mt-5 flex justify-end gap-3">
          <button
            ref={cancel}
            type="button"
            className="wl-focus h-10 rounded-full border border-text px-5 text-sm font-semibold text-text"
            onClick={() => onClose(request.id, false)}
          >
            {request.cancelLabel}
          </button>
          <button
            type="button"
            className={`wl-focus h-10 rounded-full border px-5 text-sm font-semibold ${
              request.tone === "coral"
                ? "border-coral bg-coral-surface text-text"
                : "border-transparent bg-accent text-canvas"
            }`}
            onClick={() => onClose(request.id, true)}
          >
            {request.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
