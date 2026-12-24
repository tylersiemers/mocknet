/**
 * The live event stream. One connection is shared by all components, and it
 * only exists while something shows its data.
 */
import { useSyncExternalStore } from "react";

import { api, type Metrics, read, type SessionEvent, type Update } from "./api/client";

const HISTORY = 300;
const EVENTS = 100;

export type LiveEvent = SessionEvent & { key: number };

export type LiveState = {
  status: "connecting" | "open" | "lost";
  /** The last five minutes, oldest first. */
  history: Metrics[];
  /** Newest first. */
  events: LiveEvent[];
  /** Events that the server left out since the page was opened. */
  omitted: number;
};

const initial: LiveState = {
  status: "connecting",
  history: [],
  events: [],
  omitted: 0,
};

let state = initial;
let nextKey = 0;
let source: EventSource | undefined;
const listeners = new Set<() => void>();

function change(next: Partial<LiveState>) {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

/** Joins two lists of metrics that may overlap. */
export function join(older: Metrics[], newer: Metrics[]): Metrics[] {
  const start = newer[0]?.time_ms ?? Infinity;
  const before = older.filter((metrics) => metrics.time_ms < start);
  return [...before, ...newer].slice(-HISTORY);
}

function receive(update: Update) {
  const { metrics, sessions } = update;
  const added = sessions.events.map((event) => ({ ...event, key: nextKey++ }));
  change({
    status: "open",
    history: join(state.history, [metrics]),
    events: [...added.reverse(), ...state.events].slice(0, EVENTS),
    omitted: state.omitted + sessions.omitted,
  });
}

function open() {
  const stream = new EventSource("/api/v1/events");
  source = stream;
  stream.addEventListener("update", (event) => {
    receive(JSON.parse(event.data) as Update);
  });
  stream.addEventListener("open", () => {
    change({ status: "open" });
    // Also after a lost connection, to fill the gap.
    read(api.GET("/api/v1/metrics/history"))
      .then((history) => {
        // After a restart of MockNet, what it knows is all there is.
        const last = history.at(-1)?.time_ms ?? 0;
        const newer = state.history.filter((metrics) => metrics.time_ms > last);
        change({ history: join(history, newer) });
      })
      .catch(() => {
        // The charts then fill up from now on.
      });
  });
  stream.addEventListener("error", () => {
    change({ status: "lost" });
    // Browsers give up when a proxy answers with an error, for example.
    if (stream.readyState === EventSource.CLOSED) {
      setTimeout(() => {
        if (source === stream) open();
      }, 2000);
    }
  });
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (!source) open();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      source?.close();
      source = undefined;
    }
  };
}

export function useLive(): LiveState {
  return useSyncExternalStore(
    subscribe,
    () => state,
    () => initial,
  );
}

/** Only re-renders when the status changes, not every second. */
export function useLiveStatus(): LiveState["status"] {
  return useSyncExternalStore(
    subscribe,
    () => state.status,
    () => initial.status,
  );
}
