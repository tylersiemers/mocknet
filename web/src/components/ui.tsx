"use client";

import {
  type ButtonHTMLAttributes,
  cloneElement,
  type ComponentProps,
  type ReactElement,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";

import { message } from "@/lib/api/client";

export function classes(...names: (string | false | undefined)[]): string {
  return names.filter(Boolean).join(" ");
}

const BUTTON = {
  primary: "bg-accent text-accent-ink border-transparent hover:opacity-90",
  plain: "bg-surface border-line-strong hover:bg-sunken",
  quiet: "border-transparent text-accent hover:bg-accent-soft",
  danger: "bg-surface border-line-strong text-bad hover:bg-bad-soft",
};

export function buttonClass(
  look: keyof typeof BUTTON = "plain",
  small = false,
): string {
  return classes(
    "inline-flex items-center justify-center gap-1.5 rounded-md border font-medium whitespace-nowrap disabled:opacity-50",
    small ? "px-2 py-0.5 text-[13px]" : "px-3 py-1.5",
    BUTTON[look],
  );
}

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  look?: keyof typeof BUTTON;
  small?: boolean;
};

export function Button({ look, small, className, ...rest }: ButtonProps) {
  return (
    <button
      type="button"
      {...rest}
      className={classes(buttonClass(look, small), className)}
    />
  );
}

const INPUT =
  "w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 placeholder:text-muted/80 disabled:opacity-60";

export function Input({ className, ...rest }: ComponentProps<"input">) {
  return <input {...rest} className={classes(INPUT, className)} />;
}

export function Select({ className, ...rest }: ComponentProps<"select">) {
  return <select {...rest} className={classes(INPUT, className)} />;
}

/** For text where every space counts. */
export function CodeArea({ className, ...rest }: ComponentProps<"textarea">) {
  return (
    <textarea
      spellCheck={false}
      wrap="off"
      {...rest}
      className={classes(INPUT, "font-mono text-[13px] leading-5", className)}
    />
  );
}

/** Names the one input inside, and describes it with the hint. */
export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: ReactNode;
  children: ReactElement<{ id?: string; "aria-describedby"?: string }>;
}) {
  const id = useId();
  const described = hint ? `${id}-hint` : undefined;
  return (
    <div>
      <label htmlFor={id} className="mb-1 block font-medium">
        {label}
      </label>
      {cloneElement(children, { id, "aria-describedby": described })}
      {hint && (
        <p id={described} className="mt-1 text-[13px] text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}

export function Check({
  label,
  ...rest
}: { label: ReactNode } & ComponentProps<"input">) {
  return (
    <label className="inline-flex items-center gap-2">
      <input type="checkbox" className="size-4 accent-(--accent)" {...rest} />
      {label}
    </label>
  );
}

export function Badge({
  tone = "neutral",
  children,
}: {
  tone?: "neutral" | "accent" | "good" | "bad" | "warn";
  children: ReactNode;
}) {
  const tones = {
    neutral: "bg-sunken text-muted",
    accent: "bg-accent-soft text-accent",
    good: "bg-sunken text-good",
    bad: "bg-bad-soft text-bad",
    warn: "bg-warn-soft text-warn",
  };
  return (
    <span
      className={classes(
        "inline-block rounded px-1.5 py-px text-xs font-medium whitespace-nowrap",
        tones[tone],
      )}
    >
      {children}
    </span>
  );
}

export function Notice({
  tone = "bad",
  children,
}: {
  tone?: "bad" | "warn" | "accent";
  children: ReactNode;
}) {
  const tones = {
    bad: "bg-bad-soft text-bad",
    warn: "bg-warn-soft text-warn",
    accent: "bg-accent-soft text-accent",
  };
  return (
    <div
      role={tone === "bad" ? "alert" : "status"}
      className={classes(
        "rounded-md px-3 py-2 break-words whitespace-pre-wrap",
        tones[tone],
      )}
    >
      {children}
    </div>
  );
}

export function Failure({ error }: { error: unknown }) {
  return error ? <Notice>{message(error)}</Notice> : null;
}

export function Card({
  title,
  note,
  actions,
  children,
}: {
  title: string;
  note?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <section
      aria-labelledby={id}
      className="min-w-0 rounded-lg border border-line bg-surface"
    >
      <header className="flex min-h-12 flex-wrap items-center gap-x-3 gap-y-1 border-b border-line px-4 py-2">
        <h2 id={id} className="font-semibold">
          {title}
        </h2>
        {note && <span className="text-[13px] text-muted">{note}</span>}
        {actions && <div className="ml-auto flex items-center gap-2">{actions}</div>}
      </header>
      {children}
    </section>
  );
}

export function PageHeader({
  title,
  note,
  children,
}: {
  title: ReactNode;
  note?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
      <h1 className="text-xl font-semibold">{title}</h1>
      {note && <div className="text-muted">{note}</div>}
      <div className="ml-auto flex flex-wrap items-center gap-2">{children}</div>
    </div>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="px-4 py-8 text-center text-muted">{children}</p>;
}

export function Dialog({
  title,
  wide,
  onClose,
  children,
}: {
  title: string;
  wide?: boolean;
  onClose: () => void;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-labelledby={id}
      onCancel={(event) => {
        // A file picker inside the dialog also sends this event.
        if (event.target !== dialog.current) return;
        event.preventDefault();
        onClose();
      }}
      className={classes(
        "m-auto max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] overflow-y-auto rounded-xl border border-line bg-surface text-ink shadow-2xl",
        wide ? "max-w-5xl" : "max-w-xl",
      )}
    >
      <header className="sticky top-0 z-10 flex items-center border-b border-line bg-surface px-5 py-3">
        <h2 id={id} className="text-base font-semibold">
          {title}
        </h2>
        <button
          type="button"
          aria-label="Close"
          onClick={onClose}
          className="ml-auto rounded px-2 text-lg leading-6 text-muted hover:bg-sunken"
        >
          ×
        </button>
      </header>
      <div className="p-5">{children}</div>
    </dialog>
  );
}

/** Asks before something that cannot be undone. */
export function Confirm({
  title,
  action,
  onConfirm,
  onClose,
  children,
}: {
  title: string;
  action: string;
  onConfirm: () => Promise<unknown>;
  onClose: () => void;
  children: ReactNode;
}) {
  const [error, setError] = useState<unknown>();
  const [busy, setBusy] = useState(false);
  const confirm = async () => {
    setBusy(true);
    try {
      await onConfirm();
      onClose();
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };
  return (
    <Dialog title={title} onClose={onClose}>
      <div className="space-y-4">
        <div>{children}</div>
        <Failure error={error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button look="danger" disabled={busy} onClick={confirm}>
            {action}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

export function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setState("copied");
    } catch {
      // Browsers only allow this on localhost and over HTTPS.
      setState("failed");
    }
    setTimeout(() => setState("idle"), 1500);
  };
  const labels = { idle: label, copied: "Copied", failed: "Select and copy" };
  return (
    <Button small onClick={copy}>
      <span aria-live="polite">{labels[state]}</span>
    </Button>
  );
}

export const HEAD = "px-3 py-2 text-left text-[13px] font-medium text-muted";
export const CELL = "px-3 py-1.5";
