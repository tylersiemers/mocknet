/**
 * Editing a profile as YAML text, so that its comments and layout survive.
 */
import {
  type Document,
  isAlias,
  isMap,
  isScalar,
  isSeq,
  parseDocument,
  Scalar,
  YAMLMap,
  YAMLSeq,
} from "yaml";

import type { Command, ProfileSource } from "./api/client";

export type Path = (string | number)[];
/** `undefined` removes the field. */
export type Value =
  | string
  | number
  | boolean
  | Value[]
  | { [key: string]: Value | undefined }
  | undefined;

export type Parsed =
  | { ok: true; source: ProfileSource }
  | { ok: false; error: string };

/** The only fields that are not text. MockNet reads `version: 1.10` as text. */
const TYPED = new Set(["raw", "default_lines"]);

function plain(node: unknown, document: Document, key?: string): unknown {
  if (isAlias(node)) return plain(node.resolve(document), document, key);
  if (isMap(node)) {
    return Object.fromEntries(
      node.items.map((item) => {
        const name = String(plain(item.key, document));
        return [name, plain(item.value, document, name)];
      }),
    );
  }
  if (isSeq(node)) return node.items.map((item) => plain(item, document));
  if (!isScalar(node)) return undefined;
  if (typeof node.value === "string") return node.value;
  if (key && TYPED.has(key)) return node.value;
  return node.source ?? String(node.value ?? "");
}

export function parse(yaml: string): Parsed {
  const document = parseDocument(yaml);
  const [error] = document.errors;
  if (error) return { ok: false, error: error.message };
  if (!isMap(document.contents)) {
    return { ok: false, error: "The profile must be a list of settings." };
  }
  const source = plain(document.contents, document) as ProfileSource;
  return { ok: true, source };
}

/** Words that some YAML readers take for something other than text. */
const SPECIAL = /^(y|yes|n|no|on|off|true|false|null)$/i;

function scalar(value: string): Scalar {
  const node = new Scalar(value);
  if (value.includes("\n")) node.type = Scalar.BLOCK_LITERAL;
  else if (/^[a-z][\w ./-]*$/i.test(value) && !SPECIAL.test(value)) {
    node.type = value.endsWith(" ") ? Scalar.QUOTE_DOUBLE : Scalar.PLAIN;
  } else node.type = Scalar.QUOTE_DOUBLE;
  return node;
}

function create(document: Document, value: Value): unknown {
  if (typeof value === "string") return scalar(value);
  if (Array.isArray(value)) {
    const list = new YAMLSeq();
    list.items = value.map((item) => create(document, item));
    // Short lists of words read best on one line.
    list.flow = value.every((item) => typeof item === "string");
    return list;
  }
  if (typeof value === "object") {
    const map = new YAMLMap();
    for (const [key, item] of Object.entries(value)) {
      if (item !== undefined) map.set(scalar(key), create(document, item));
    }
    return map;
  }
  return document.createNode(value);
}

function edit(yaml: string, change: (document: Document) => void): string {
  const document = parseDocument(yaml);
  change(document);
  return document.toString({ lineWidth: 0 });
}

/** Sets one field, or removes it. An emptied list or map is removed too. */
export function set(yaml: string, path: Path, value: Value): string {
  return edit(yaml, (document) => {
    if (value === undefined) {
      if (!document.hasIn(path)) return;
      document.deleteIn(path);
      const parent = path.slice(0, -1);
      const rest = parent.length > 0 && document.getIn(parent);
      if ((isMap(rest) || isSeq(rest)) && rest.items.length === 0) {
        document.deleteIn(parent);
      }
      return;
    }
    const old = document.getIn(path, true);
    if (isScalar(old) && typeof value === "string") {
      const next = scalar(value);
      old.value = next.value;
      old.type = next.type;
      return;
    }
    // A collection that does not exist yet starts on lines of its own.
    const parent = path.slice(0, -1);
    if (parent.length > 0 && !document.hasIn(parent)) {
      const list = typeof path[path.length - 1] === "number";
      document.setIn(parent, document.createNode(list ? [] : {}));
    }
    document.setIn(path, create(document, value));
  });
}

function commandValue(command: Command): Value {
  const { match, output, raw, modes } = command;
  return {
    match: typeof match === "string" ? match : { regex: match.regex },
    modes: modes ?? undefined,
    raw: raw || undefined,
    output,
  };
}

/** Changes the command at an index, or adds one at the end. */
export function putCommand(
  yaml: string,
  command: Command,
  index?: number,
): string {
  const parsed = parse(yaml);
  if (!parsed.ok) throw new Error(parsed.error);
  const commands = parsed.source.commands ?? [];
  if (index === undefined) {
    return set(yaml, ["commands", commands.length], commandValue(command));
  }
  const old = commands[index];
  let next = yaml;
  // Field by field, so that comments inside the command stay.
  const fields = commandValue(command) as Record<string, Value>;
  for (const [name, value] of Object.entries(fields)) {
    const before = (commandValue(old) as Record<string, Value>)[name];
    if (JSON.stringify(before) !== JSON.stringify(value)) {
      next = set(next, ["commands", index, name], value);
    }
  }
  return next;
}

/** A child of a profile with one command, to try that command out. */
export function trialProfile(parent: string, command: Command): string {
  let yaml = set("{}", ["name"], `${parent} (unsaved)`);
  yaml = set(yaml, ["extends"], parent);
  return putCommand(yaml, command);
}

export function newProfile(fields: {
  name: string;
  vendor: string;
  os: string;
  parent: string;
}): string {
  const text = (value: string) => JSON.stringify(value);
  const { name, vendor, os, parent } = fields;
  const labels = [
    `name: ${text(name)}`,
    parent && `extends: ${text(parent)}`,
    vendor && `vendor: ${text(vendor)}`,
    os && `os: ${text(os)}`,
  ].filter(Boolean);
  if (parent) return `${labels.join("\n")}\n`;
  return `${labels.join("\n")}
initial_mode: main
modes:
  main: { prompt: "{{ hostname }}> " }
unknown_command: "unknown command: {{ command }}"
variables:
  version: "1.0"
commands:
  - match: show version
    output: |
      {{ hostname }} runs version {{ version }}
`;
}
