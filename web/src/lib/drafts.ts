/**
 * Unsaved profile edits. They survive moving between pages, though not
 * closing the browser tab.
 */
import { useSyncExternalStore } from "react";

export type Draft = {
  /** What the server had when the edit began. */
  base: string;
  yaml: string;
};

const drafts = new Map<string, Draft>();
const listeners = new Set<() => void>();

const warn = (event: BeforeUnloadEvent) => event.preventDefault();

export function setDraft(name: string, draft: Draft | undefined) {
  if (draft && draft.yaml !== draft.base) drafts.set(name, draft);
  else drafts.delete(name);
  if (drafts.size > 0) window.addEventListener("beforeunload", warn);
  else window.removeEventListener("beforeunload", warn);
  for (const listener of listeners) listener();
}

/** Drops what was saved. Edits made while saving stay a draft. */
export function draftSaved(name: string, yaml: string) {
  const draft = drafts.get(name);
  setDraft(name, draft && { base: yaml, yaml: draft.yaml });
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useDraft(name: string): Draft | undefined {
  return useSyncExternalStore(
    subscribe,
    () => drafts.get(name),
    () => undefined,
  );
}
