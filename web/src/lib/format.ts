import type { Command, Credentials, DeviceSummary, Pattern } from "./api/client";

const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const short = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

/** A count or a rate, with a decimal only where it matters. */
export function number(value: number): string {
  if (value >= 100_000) return short.format(value);
  if (value > 0 && value < 9.95 && !Number.isInteger(value)) {
    return value.toFixed(1);
  }
  return whole.format(value);
}

export function milliseconds(value: number): string {
  if (value >= 1000) return `${(value / 1000).toFixed(1)} s`;
  if (value >= 10) return `${Math.round(value)} ms`;
  return `${value.toFixed(value < 1 ? 2 : 1)} ms`;
}

export function plural(count: number, one: string, many = `${one}s`): string {
  return `${whole.format(count)} ${count === 1 ? one : many}`;
}

export function ago(time: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - time) / 1000));
  if (seconds < 5) return "just now";
  if (seconds < 60) return `${seconds} s ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours} h ago` : `${Math.floor(hours / 24)} d ago`;
}

export function clock(time: number): string {
  return new Date(time).toLocaleTimeString([], { hourCycle: "h23" });
}

export function patternText(pattern: Pattern): string {
  return typeof pattern === "string" ? pattern : pattern.regex;
}

export function isRegex(pattern: Pattern): boolean {
  return typeof pattern !== "string";
}

/** Where a command works, for people to read. */
export function modesText(command: Command): string {
  return command.modes?.join(", ") ?? "every mode";
}

export function loginName(credentials: Credentials): string {
  return typeof credentials === "string" ? "admin" : credentials.username;
}

export function sshCommand(device: DeviceSummary): string {
  const user = loginName(device.credentials);
  // A username can hold anything, and this ends up in a shell.
  const quoted = /^[\w.-]+$/.test(user) ? user : `'${user.replaceAll("'", `'\\''`)}'`;
  return `ssh -p ${device.port} ${quoted}@${device.address}`;
}

/** Splits what people type into a list, at commas and spaces. */
export function words(text: string): string[] {
  return [...new Set(text.split(/[\s,;]+/).filter(Boolean))];
}

/** The placeholders of a hostname pattern that need a list of values. */
export function placeholders(pattern: string): string[] {
  const names = [...pattern.matchAll(/\{([^{}]+)\}/g)].map((match) => match[1]);
  return [...new Set(names.filter((name) => !/^n(:0\d+)?$/.test(name)))];
}
