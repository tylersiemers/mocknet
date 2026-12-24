"use client";

import { type FormEvent, useState } from "react";

import type { Command } from "@/lib/api/client";
import { isRegex, patternText } from "@/lib/format";
import { trialProfile } from "@/lib/profile-yaml";
import { useTrial } from "@/lib/queries";

import { CommandFields } from "./command-fields";
import { Terminal, useSettled } from "./terminal";
import { Button, Dialog, Failure, Field, Input } from "./ui";

/** Adds or edits one command, and shows what a device would answer. */
export function CommandDialog({
  title,
  profile,
  deviceId,
  initial,
  save,
  onClose,
}: {
  title: string;
  /** Whose modes and variables the command can use. */
  profile: string;
  /** The device to preview on, if there is one. */
  deviceId?: number;
  initial: Command;
  save: (command: Command) => Promise<unknown>;
  onClose: () => void;
}) {
  const [command, setCommand] = useState(initial);
  const [typed, setTyped] = useState<string>();
  const [error, setError] = useState<unknown>();
  const [busy, setBusy] = useState(false);

  const pattern = patternText(command.match);
  const line = typed ?? (isRegex(command.match) ? "" : pattern);
  const complete = pattern.trim() !== "" && command.modes?.length !== 0;
  const yaml = trialProfile(profile, complete ? command : { match: "x", output: "" });
  const mode = command.modes?.[0];
  const settled = useSettled(JSON.stringify({ yaml, command: line, mode, deviceId }));
  const trial = useTrial(JSON.parse(settled));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true);
    try {
      await save(command);
      onClose();
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };
  return (
    <Dialog title={title} wide onClose={onClose}>
      <form onSubmit={submit}>
        <div className="grid gap-6 md:grid-cols-2">
          <CommandFields
            command={command}
            modes={trial.data?.modes ?? []}
            onChange={setCommand}
          />
          <div className="min-w-0 space-y-3">
            <Field label="Preview" hint="What a client would see after typing this.">
              <Input
                value={line}
                placeholder={isRegex(command.match) ? "Type a line that should match" : ""}
                onChange={(event) => setTyped(event.target.value)}
                className="font-mono text-[13px]"
              />
            </Field>
            <Terminal
              command={line}
              preview={trial.data}
              error={trial.error}
              own={`${profile} (unsaved)`}
            />
          </div>
        </div>
        <div className="mt-5 space-y-3">
          <Failure error={error} />
          <div className="flex justify-end gap-2">
            <Button onClick={onClose}>Cancel</Button>
            <Button type="submit" look="primary" disabled={busy || !complete}>
              Save command
            </Button>
          </div>
        </div>
      </form>
    </Dialog>
  );
}
