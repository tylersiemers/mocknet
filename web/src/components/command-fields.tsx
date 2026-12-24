"use client";

import type { Command } from "@/lib/api/client";
import { isRegex, patternText } from "@/lib/format";

import { Check, CodeArea, Field, Input } from "./ui";

/** The form for one command, without a save button. */
export function CommandFields({
  command,
  modes,
  onChange,
  rows = 12,
}: {
  command: Command;
  /** Every mode of the profile. */
  modes: string[];
  onChange: (command: Command) => void;
  rows?: number;
}) {
  const text = patternText(command.match);
  const regex = isRegex(command.match);
  const match = (text: string, regex: boolean) =>
    onChange({ ...command, match: regex ? { regex: text } : text });
  const limited = command.modes ?? null;
  const toggleMode = (mode: string, on: boolean) => {
    const others = (limited ?? []).filter((name) => name !== mode);
    onChange({ ...command, modes: on ? [...others, mode] : others });
  };
  return (
    <div className="space-y-4">
      <div>
        <Field
          label="Command"
          hint={
            regex
              ? "The expression must match the whole line. Named groups such as (?P<port>[0-9]+) become variables."
              : "Clients can also abbreviate it, as in “sh ver”."
          }
        >
          <Input
            required
            value={text}
            onChange={(event) => match(event.target.value, regex)}
            className="font-mono text-[13px]"
          />
        </Field>
        <div className="mt-2">
          <Check
            label="Regular expression"
            checked={regex}
            onChange={(event) => match(text, event.target.checked)}
          />
        </div>
      </div>
      <Field
        label="Output"
        hint={
          command.raw
            ? "Sent exactly as written."
            : "Can use variables, such as {{ hostname }}."
        }
      >
        <CodeArea
          rows={rows}
          value={command.output}
          onChange={(event) => onChange({ ...command, output: event.target.value })}
        />
      </Field>
      <Check
        label="Raw: send the output without filling in variables"
        checked={command.raw ?? false}
        onChange={(event) => onChange({ ...command, raw: event.target.checked })}
      />
      <fieldset className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <legend className="mb-1 font-medium">Works in</legend>
        <Check
          label="Every mode"
          checked={limited === null}
          onChange={(event) =>
            onChange({ ...command, modes: event.target.checked ? undefined : modes })
          }
        />
        {limited !== null &&
          modes.map((mode) => (
            <Check
              key={mode}
              label={mode}
              checked={limited.includes(mode)}
              onChange={(event) => toggleMode(mode, event.target.checked)}
            />
          ))}
      </fieldset>
    </div>
  );
}
