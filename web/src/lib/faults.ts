import type { Faults, FaultPolicy } from "./api/client";
import { milliseconds, plural } from "./format";

export type Setting = keyof Faults;

/** A share from 0 to 1 as a percentage, without rounding small ones to zero. */
export function percent(rate: number): string {
  return `${Number((rate * 100).toPrecision(4))}%`;
}

const DESCRIBE: { [S in Setting]-?: (value: NonNullable<Faults[S]>) => string } = {
  delay: ({ min_ms, max_ms }) => {
    if (max_ms === 0) return "No delay";
    if (min_ms === max_ms) return `Answers after ${milliseconds(min_ms)}`;
    return `Answers after ${min_ms === 0 ? 0 : milliseconds(min_ms)} to ${milliseconds(max_ms)}`;
  },
  slow_output: ({ chunk_bytes, interval_ms }) =>
    interval_ms === 0
      ? "Output at full speed"
      : `Sends ${plural(chunk_bytes, "byte")} every ${milliseconds(interval_ms)}`,
  auth_failure_rate: (rate) =>
    rate === 0 ? "Accepts good logins" : `Rejects ${percent(rate)} of logins`,
  refuse_rate: (rate) =>
    rate === 0 ? "Refuses no connections" : `Refuses ${percent(rate)} of connections`,
  hang_rate: (rate) =>
    rate === 0 ? "Hangs no connections" : `Hangs ${percent(rate)} of connections`,
  drop_rate: (rate) =>
    rate === 0
      ? "Drops no sessions"
      : `Drops the session during ${percent(rate)} of commands`,
  max_sessions: (limit) =>
    limit === 0 ? "Any number of sessions" : `At most ${plural(limit, "session")}`,
};

/** What a policy sets, for people to read. */
export function describeFaults(faults: Faults): { setting: Setting; text: string }[] {
  const settings = Object.keys(DESCRIBE) as Setting[];
  return settings.flatMap((setting) => {
    const value = faults[setting];
    if (value === undefined || value === null) return [];
    const describe = DESCRIBE[setting] as (value: unknown) => string;
    return [{ setting, text: describe(value) }];
  });
}

/** Whom a policy is for, for people to read. */
export function describeTarget({ fleet, tags = [], devices = [] }: FaultPolicy): string {
  const parts = [
    fleet && "Every device",
    tags.length > 0 && `${tags.length === 1 ? "Tag" : "Tags"} ${tags.join(", ")}`,
    devices.length > 0 && plural(devices.length, "single device"),
  ];
  return parts.filter(Boolean).join("; ") || "Nothing yet";
}
