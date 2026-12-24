"use client";

import { type ReactNode, useState } from "react";

import type { Command, ProfileDetail, ProfileSource } from "@/lib/api/client";
import { isRegex, patternText, words } from "@/lib/format";
import { inherited } from "@/lib/pipes";
import { type Path, putCommand, set, type Value } from "@/lib/profile-yaml";

import { CommandFields } from "./command-fields";
import {
  Badge,
  Button,
  Check,
  classes,
  CodeArea,
  Empty,
  Field,
  Input,
  Select,
} from "./ui";

/** What every tab of the editor works with. */
export type Editor = {
  yaml: string;
  source: ProfileSource;
  /** The parent profile and its parents, nearest first. */
  parents: ProfileDetail[];
  /** Every mode, inherited ones included. */
  modes: string[];
  onChange: (yaml: string) => void;
};

function useSetter({ yaml, onChange }: Editor) {
  return (path: Path, value: Value) => onChange(set(yaml, path, value));
}

/** A setting that is inherited while its field is empty. */
function TextSetting({
  editor,
  name,
  label,
  hint,
  area,
}: {
  editor: Editor;
  name: "vendor" | "os" | "ssh_version" | "ansible_network_os" | "unknown_command" | "login_banner";
  label: string;
  hint?: ReactNode;
  area?: boolean;
}) {
  const setValue = useSetter(editor);
  const own = editor.source[name];
  const parent = inherited(editor.parents, name);
  const value = own ?? "";
  const change = (text: string) => setValue([name], text === "" ? undefined : text);
  const note = parent && !own ? `Inherited from ${parent.from}. ` : "";
  const placeholder = parent?.value;
  return (
    <Field
      label={label}
      hint={
        (note || hint) && (
          <>
            {note}
            {hint}
          </>
        )
      }
    >
      {area ? (
        <CodeArea
          rows={4}
          value={value}
          placeholder={placeholder}
          onChange={(event) => change(event.target.value)}
        />
      ) : (
        <Input
          value={value}
          placeholder={placeholder}
          onChange={(event) => change(event.target.value)}
        />
      )}
    </Field>
  );
}

export function GeneralTab({ editor }: { editor: Editor }) {
  const setValue = useSetter(editor);
  const { source, parents, modes } = editor;
  const initial = inherited(parents, "initial_mode");
  const logout = inherited(parents, "logout_commands");
  const paging = source.paging ?? undefined;
  const parentPaging = inherited(parents, "paging");
  const pipes = source.pipes ?? undefined;
  const parentPipes = inherited(parents, "pipes");
  return (
    <div className="space-y-6">
      <div className="grid gap-4 sm:grid-cols-2">
        <TextSetting editor={editor} name="vendor" label="Vendor" />
        <TextSetting editor={editor} name="os" label="Operating system" />
        <TextSetting
          editor={editor}
          name="ssh_version"
          label="SSH version"
          hint="What the SSH server announces, such as Cisco-1.25."
        />
        <TextSetting
          editor={editor}
          name="ansible_network_os"
          label="Ansible platform"
          hint="ansible_network_os in exports, such as cisco.ios.ios."
        />
        <Field label="Mode after login">
          <Select
            value={source.initial_mode ?? ""}
            onChange={(event) => setValue(["initial_mode"], event.target.value || undefined)}
          >
            {(initial || !source.initial_mode) && (
              <option value="">
                {initial ? `Inherited: ${initial.value}` : "Choose a mode"}
              </option>
            )}
            {modes.map((mode) => (
              <option key={mode}>{mode}</option>
            ))}
          </Select>
        </Field>
        <ListSetting
          key={`logout ${source.logout_commands?.length === undefined}`}
          label="Logout commands"
          value={source.logout_commands ?? undefined}
          placeholder={(logout?.value ?? ["exit"]).join(", ")}
          onChange={(value) => setValue(["logout_commands"], value)}
        />
      </div>
      <TextSetting
        editor={editor}
        name="unknown_command"
        label="Error for unknown commands"
        hint="{{ command }} is what the client typed."
        area
      />
      <TextSetting editor={editor} name="login_banner" label="Banner before login" area />

      <fieldset className="space-y-3">
        <legend className="mb-1 font-medium">Paging</legend>
        <Check
          label={
            parentPaging
              ? `Define here instead of inheriting from ${parentPaging.from}`
              : "Pause long output"
          }
          checked={paging !== undefined}
          onChange={(event) =>
            setValue(
              ["paging"],
              event.target.checked
                ? pagingValue(parentPaging?.value ?? { prompt: " --More-- ", default_lines: 24 })
                : undefined,
            )
          }
        />
        {paging && (
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Prompt">
              <Input
                value={paging.prompt}
                onChange={(event) => setValue(["paging", "prompt"], event.target.value)}
                className="font-mono text-[13px]"
              />
            </Field>
            <Field label="Lines, if the client names no screen height">
              <Input
                type="number"
                min={1}
                value={paging.default_lines}
                onChange={(event) =>
                  setValue(["paging", "default_lines"], Number(event.target.value))
                }
              />
            </Field>
            <ListSetting
              label="Commands that turn paging off"
              value={paging.disable_commands}
              placeholder="None"
              onChange={(value) => setValue(["paging", "disable_commands"], value)}
            />
            <Field
              label="Command that sets the length"
              hint="A number follows it, such as terminal length 50."
            >
              <Input
                value={paging.length_command ?? ""}
                placeholder="None"
                onChange={(event) =>
                  setValue(["paging", "length_command"], event.target.value || undefined)
                }
              />
            </Field>
            <Field label="Message when paging is turned off">
              <Input
                value={paging.disable_output ?? ""}
                placeholder="None"
                onChange={(event) =>
                  setValue(["paging", "disable_output"], event.target.value || undefined)
                }
              />
            </Field>
          </div>
        )}
      </fieldset>

      <fieldset className="space-y-3">
        <legend className="mb-1 font-medium">Output pipes, such as “| include”</legend>
        <Check
          label={
            parentPipes
              ? `Define here instead of inheriting from ${parentPipes.from}`
              : "Support output pipes"
          }
          checked={pipes !== undefined}
          onChange={(event) =>
            setValue(
              ["pipes"],
              event.target.checked
                ? (parentPipes?.value ?? {
                    include: "include",
                    exclude: "exclude",
                    begin: "begin",
                    section: "section",
                  })
                : undefined,
            )
          }
        />
        {pipes && <Pipes pipes={pipes} setValue={setValue} />}
      </fieldset>
    </div>
  );
}

function pagingValue(paging: NonNullable<ProfileSource["paging"]>): Value {
  const { prompt, default_lines, disable_commands, length_command, disable_output } = paging;
  return {
    prompt,
    default_lines,
    disable_commands,
    length_command: length_command ?? undefined,
    disable_output,
  };
}

/** Commands contain spaces, so only commas separate them. */
function ListSetting({
  label,
  value,
  placeholder,
  onChange,
}: {
  label: string;
  value: string[] | undefined;
  placeholder: string;
  onChange: (value: string[] | undefined) => void;
}) {
  // Kept as typed, or the comma would vanish before the next word.
  const [text, setText] = useState(value?.join(", ") ?? "");
  return (
    <Field label={label} hint="Separated by commas.">
      <Input
        value={text}
        placeholder={placeholder}
        onChange={(event) => {
          setText(event.target.value);
          const items = event.target.value.split(",").map((item) => item.trim());
          const list = items.filter(Boolean);
          onChange(list.length > 0 ? list : undefined);
        }}
      />
    </Field>
  );
}

const FILTERS = ["include", "exclude", "begin", "section", "no-more"] as const;

function Pipes({
  pipes,
  setValue,
}: {
  pipes: NonNullable<ProfileSource["pipes"]>;
  setValue: (path: Path, value: Value) => void;
}) {
  const [keyword, setKeyword] = useState("");
  const add = () => {
    setValue(["pipes", keyword.trim()], "include");
    setKeyword("");
  };
  return (
    <div className="space-y-2">
      {Object.entries(pipes).map(([word, filter]) => (
        <div key={word} className="flex items-center gap-3">
          <code className="w-32 font-mono text-[13px]">| {word}</code>
          <Select
            aria-label={`What ${word} does`}
            value={filter}
            onChange={(event) => setValue(["pipes", word], event.target.value)}
            className="max-w-44"
          >
            {FILTERS.map((name) => (
              <option key={name}>{name}</option>
            ))}
          </Select>
          <Button
            small
            look="quiet"
            aria-label={`Remove pipe ${word}`}
            onClick={() => setValue(["pipes", word], undefined)}
          >
            Remove
          </Button>
        </div>
      ))}
      <div className="flex items-center gap-2">
        <Input
          aria-label="New keyword"
          placeholder="New keyword"
          value={keyword}
          onChange={(event) => setKeyword(event.target.value)}
          className="max-w-44"
        />
        <Button disabled={!keyword.trim() || keyword.trim() in pipes} onClick={add}>
          Add
        </Button>
      </div>
    </div>
  );
}

export function ModesTab({ editor }: { editor: Editor }) {
  const setValue = useSetter(editor);
  const { source, parents, modes } = editor;
  const [name, setName] = useState("");
  const own = source.modes ?? {};
  const fromParent = (mode: string) =>
    parents.find(({ source }) => source.modes?.[mode]);
  const transitions = source.transitions ?? [];
  const added = name.trim();
  return (
    <div className="space-y-6">
      <section className="space-y-3">
        <h3 className="font-medium">Modes</h3>
        {modes.map((mode) => {
          const parent = fromParent(mode);
          const mine = own[mode];
          const shown = mine ?? parent?.source.modes?.[mode];
          if (!shown) return null;
          const silent = shown.unknown_command === "";
          return (
            <div key={mode} className="rounded-md border border-line p-3">
              <div className="mb-2 flex items-center gap-2">
                <strong className="font-mono text-[13px]">{mode}</strong>
                {!mine && <Badge>Inherited from {parent?.name}</Badge>}
                <span className="ml-auto" />
                {mine ? (
                  <Button
                    small
                    look="quiet"
                    aria-label={`Remove mode ${mode}`}
                    onClick={() => setValue(["modes", mode], undefined)}
                  >
                    {parent ? `Use the one of ${parent.name}` : "Remove"}
                  </Button>
                ) : (
                  <Button
                    small
                    look="quiet"
                    onClick={() =>
                      setValue(["modes", mode], {
                        prompt: shown.prompt,
                        unknown_command: shown.unknown_command ?? undefined,
                      })
                    }
                  >
                    Override
                  </Button>
                )}
              </div>
              <Input
                aria-label={`Prompt of mode ${mode}`}
                disabled={!mine}
                value={shown.prompt}
                onChange={(event) => setValue(["modes", mode, "prompt"], event.target.value)}
                className="font-mono text-[13px]"
              />
              <div className="mt-2 space-y-2">
                <Check
                  label="Accept any command silently"
                  disabled={!mine}
                  checked={silent}
                  onChange={(event) =>
                    setValue(
                      ["modes", mode, "unknown_command"],
                      event.target.checked ? "" : undefined,
                    )
                  }
                />
                {!silent && (
                  <Input
                    aria-label={`Error for unknown commands in mode ${mode}`}
                    disabled={!mine}
                    placeholder="Error for unknown commands: as in the rest of the profile"
                    value={shown.unknown_command ?? ""}
                    onChange={(event) =>
                      setValue(
                        ["modes", mode, "unknown_command"],
                        event.target.value || undefined,
                      )
                    }
                    className="font-mono text-[13px]"
                  />
                )}
              </div>
            </div>
          );
        })}
        <div className="flex gap-2">
          <Input
            aria-label="Name of the new mode"
            placeholder="Name of a new mode"
            value={name}
            onChange={(event) => setName(event.target.value)}
            className="max-w-60"
          />
          <Button
            disabled={!added || modes.includes(added)}
            onClick={() => {
              setValue(["modes", added], { prompt: `{{ hostname }}(${added})#` });
              setName("");
            }}
          >
            Add mode
          </Button>
        </div>
      </section>

      <section className="space-y-3">
        <h3 className="font-medium">Commands that change the mode</h3>
        {transitions.length > 0 && (
          <div className="hidden grid-cols-[1fr_1.4fr_1fr_5rem] gap-2 text-[13px] text-muted sm:grid">
            <span>From</span>
            <span>Command</span>
            <span>To</span>
          </div>
        )}
        {transitions.map((transition, index) => {
          const path = ["transitions", index];
          const regex = isRegex(transition.command);
          const from =
            typeof transition.from === "string" ? [transition.from] : transition.from;
          return (
            <div
              key={index}
              className="grid grid-cols-1 items-start gap-2 sm:grid-cols-[1fr_1.4fr_1fr_5rem]"
            >
              <FromModes
                key={from.length === 0 ? "none" : "some"}
                index={index}
                from={from}
                onChange={(from) =>
                  setValue([...path, "from"], from.length === 1 ? from[0] : from)
                }
              />
              <div>
                <Input
                  aria-label={`Command of transition ${index + 1}`}
                  value={patternText(transition.command)}
                  onChange={(event) =>
                    setValue(
                      [...path, "command"],
                      regex ? { regex: event.target.value } : event.target.value,
                    )
                  }
                  className="font-mono text-[13px]"
                />
                {regex && <Badge>regex</Badge>}
              </div>
              <Select
                aria-label={`Target of transition ${index + 1}`}
                value={transition.to}
                onChange={(event) => setValue([...path, "to"], event.target.value)}
              >
                {[...new Set([...modes, transition.to])].map((mode) => (
                  <option key={mode}>{mode}</option>
                ))}
              </Select>
              <Button
                small
                look="quiet"
                aria-label={`Remove transition ${index + 1}`}
                onClick={() => setValue(path, undefined)}
              >
                Remove
              </Button>
            </div>
          );
        })}
        <Button
          disabled={modes.length === 0}
          onClick={() =>
            setValue(["transitions", transitions.length], {
              from: modes[0],
              command: "new command",
              to: modes[modes.length - 1],
            })
          }
        >
          Add transition
        </Button>
        <Inherits what="transitions" parents={parents} />
      </section>
    </div>
  );
}

function FromModes({
  index,
  from,
  onChange,
}: {
  index: number;
  from: string[];
  onChange: (from: string[]) => void;
}) {
  const [text, setText] = useState(from.join(", "));
  return (
    <Input
      aria-label={`Start of transition ${index + 1}, one or more modes`}
      value={text}
      onChange={(event) => {
        setText(event.target.value);
        onChange(words(event.target.value));
      }}
    />
  );
}

function Inherits({
  what,
  parents,
}: {
  what: "transitions" | "commands";
  parents: ProfileDetail[];
}) {
  const found = parents.filter(({ source }) => (source[what]?.length ?? 0) > 0);
  if (found.length === 0) return null;
  const list = found.map(({ name, source }) => `${source[what]?.length} from ${name}`);
  return (
    <p className="text-[13px] text-muted">
      Also inherited: {list.join(", ")}. Those defined here win.
    </p>
  );
}

export function VariablesTab({ editor }: { editor: Editor }) {
  const setValue = useSetter(editor);
  const { source, parents } = editor;
  const [name, setName] = useState("");
  const own = source.variables ?? {};
  const rows = new Map(
    Object.entries(own).map(([name, value]) => [name, { value, from: undefined as string | undefined }]),
  );
  for (const parent of parents) {
    for (const [name, value] of Object.entries(parent.source.variables ?? {})) {
      if (!rows.has(name)) rows.set(name, { value, from: parent.name });
    }
  }
  const added = name.trim();
  return (
    <div className="space-y-3">
      <p className="text-muted">
        Output refers to a variable as <code>{"{{ name }}"}</code>. Generated values
        differ on every device: <code>#</code> becomes a digit, <code>@</code> an
        uppercase letter or digit, and <code>%</code> a lowercase hex digit.
      </p>
      {[...rows].map(([name, { value, from }]) => {
        const generated = typeof value !== "string";
        const text = generated ? value.generate : value;
        const store = (text: string, generated: boolean) =>
          setValue(["variables", name], generated ? { generate: text } : text);
        return (
          <div
            key={name}
            className="grid grid-cols-[minmax(6rem,10rem)_minmax(0,1fr)_7rem_6.5rem] items-center gap-2"
          >
            <code className="truncate font-mono text-[13px]" title={name}>
              {name}
            </code>
            <Input
              aria-label={`Value of ${name}`}
              disabled={from !== undefined}
              value={text}
              onChange={(event) =>
                generated
                  ? setValue(["variables", name, "generate"], event.target.value)
                  : store(event.target.value, false)
              }
              className="font-mono text-[13px]"
            />
            <Check
              label="Generated"
              disabled={from !== undefined}
              checked={generated}
              onChange={(event) => store(text, event.target.checked)}
            />
            {from === undefined ? (
              <Button
                small
                look="quiet"
                aria-label={`Remove variable ${name}`}
                onClick={() => setValue(["variables", name], undefined)}
              >
                Remove
              </Button>
            ) : (
              <Button
                small
                look="quiet"
                title={`Inherited from ${from}`}
                onClick={() => store(text, generated)}
              >
                Override
              </Button>
            )}
          </div>
        );
      })}
      <div className="flex gap-2">
        <Input
          aria-label="Name of the new variable"
          placeholder="Name of a new variable"
          value={name}
          onChange={(event) => setName(event.target.value)}
          className="max-w-60"
        />
        <Button
          disabled={!/^[A-Za-z_]\w*$/.test(added) || added in own}
          onClick={() => {
            setValue(["variables", added], "value");
            setName("");
          }}
        >
          Add variable
        </Button>
      </div>
    </div>
  );
}

export function CommandsTab({
  editor,
  selected,
  onSelect,
}: {
  editor: Editor;
  selected: number;
  onSelect: (index: number, command?: Command) => void;
}) {
  const { yaml, source, parents, modes, onChange } = editor;
  const [search, setSearch] = useState("");
  const commands = source.commands ?? [];
  const command = commands[selected] as Command | undefined;
  const add = () => {
    let text = "show something";
    for (let n = 2; commands.some(({ match }) => match === text); n++) {
      text = `show something ${n}`;
    }
    const added = { match: text, output: "" };
    onChange(putCommand(yaml, added));
    onSelect(commands.length, added);
    setSearch("");
  };
  return (
    <div className="grid gap-5 md:grid-cols-[14rem_minmax(0,1fr)]">
      <div className="space-y-2">
        <Input
          type="search"
          aria-label="Search commands"
          placeholder="Search commands"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        <ul className="max-h-[32rem] overflow-y-auto">
          {commands.map((item, index) => {
            const text = patternText(item.match);
            if (!text.toLowerCase().includes(search.trim().toLowerCase())) return null;
            return (
              <li key={index}>
                <button
                  type="button"
                  aria-current={index === selected}
                  onClick={() => onSelect(index, item)}
                  className={classes(
                    "w-full rounded px-2 py-1.5 text-left font-mono text-[13px] break-all",
                    index === selected ? "bg-accent-soft text-accent" : "hover:bg-sunken",
                  )}
                >
                  {text || "(empty)"} {isRegex(item.match) && <Badge>regex</Badge>}
                </button>
              </li>
            );
          })}
        </ul>
        <Button className="w-full" onClick={add}>
          Add command
        </Button>
        <Inherits what="commands" parents={parents} />
      </div>
      {command ? (
        <div className="space-y-4">
          <CommandFields
            command={command}
            modes={modes}
            rows={18}
            onChange={(command) => onChange(putCommand(yaml, command, selected))}
          />
          <Button
            look="danger"
            onClick={() => {
              onChange(set(yaml, ["commands", selected], undefined));
              const next = Math.max(0, selected - 1);
              onSelect(next, commands[next]);
            }}
          >
            Delete command
          </Button>
        </div>
      ) : (
        <Empty>This profile has no commands of its own.</Empty>
      )}
    </div>
  );
}
