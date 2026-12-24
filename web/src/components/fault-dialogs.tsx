"use client";

import Link from "next/link";
import { type FormEvent, type ReactNode, useState } from "react";

import type { FaultPolicy, Faults, PolicyDetail } from "@/lib/api/client";
import { describeFaults, percent, type Setting } from "@/lib/faults";
import { plural, words } from "@/lib/format";
import {
  changePolicyDevices,
  createPolicy,
  replacePolicy,
  useChange,
  usePolicies,
  useTags,
} from "@/lib/queries";

import { Button, Check, Dialog, Empty, Failure, Field, Input, Notice, Select } from "./ui";

/** The texts of the form. A setting that is not in `on` is left out. */
type Draft = {
  on: ReadonlySet<Setting>;
  values: Record<Value, string>;
};
type Value =
  | "min_ms"
  | "max_ms"
  | "chunk_bytes"
  | "interval_ms"
  | "auth_failure_rate"
  | "refuse_rate"
  | "hang_rate"
  | "drop_rate"
  | "max_sessions";

function draftOf(faults: Faults): Draft {
  const rate = (value: number | null | undefined, other: string) =>
    typeof value === "number" ? percent(value).slice(0, -1) : other;
  const { delay, slow_output: slow } = faults;
  return {
    on: new Set(describeFaults(faults).map(({ setting }) => setting)),
    values: {
      min_ms: String(delay?.min_ms ?? 100),
      max_ms: String(delay?.max_ms ?? 1000),
      chunk_bytes: String(slow?.chunk_bytes ?? 64),
      interval_ms: String(slow?.interval_ms ?? 50),
      auth_failure_rate: rate(faults.auth_failure_rate, "10"),
      refuse_rate: rate(faults.refuse_rate, "10"),
      hang_rate: rate(faults.hang_rate, "5"),
      drop_rate: rate(faults.drop_rate, "5"),
      max_sessions: String(faults.max_sessions ?? 5),
    },
  };
}

function faultsOf({ on, values }: Draft): Faults {
  const rate = (name: "auth_failure_rate" | "refuse_rate" | "hang_rate" | "drop_rate") =>
    on.has(name) ? Number(values[name]) / 100 : undefined;
  return {
    delay: on.has("delay")
      ? { min_ms: Number(values.min_ms), max_ms: Number(values.max_ms) }
      : undefined,
    slow_output: on.has("slow_output")
      ? {
          chunk_bytes: Number(values.chunk_bytes),
          interval_ms: Number(values.interval_ms),
        }
      : undefined,
    auth_failure_rate: rate("auth_failure_rate"),
    refuse_rate: rate("refuse_rate"),
    hang_rate: rate("hang_rate"),
    drop_rate: rate("drop_rate"),
    max_sessions: on.has("max_sessions") ? Number(values.max_sessions) : undefined,
  };
}

/** One number inside a sentence. */
function NumberInput({
  label,
  ...rest
}: { label: string } & Parameters<typeof Input>[0]) {
  return (
    <Input
      type="number"
      aria-label={label}
      required
      min={0}
      {...rest}
      className="mx-1 inline-block w-24! py-0.5!"
    />
  );
}

function FaultFields({ draft, onChange }: { draft: Draft; onChange: (draft: Draft) => void }) {
  const { on, values } = draft;
  const input = (name: Value, label: string, rest: Parameters<typeof Input>[0] = {}) => (
    <NumberInput
      label={label}
      value={values[name]}
      onChange={(event) =>
        onChange({ ...draft, values: { ...values, [name]: event.target.value } })
      }
      {...rest}
    />
  );
  const share = (name: Value, label: string) =>
    input(name, label, { max: 100, step: "any" });
  const rows: { setting: Setting; label: string; children: ReactNode }[] = [
    {
      setting: "delay",
      label: "Response delay",
      children: (
        <>
          Answer each command after {input("min_ms", "Shortest delay")} to
          {input("max_ms", "Longest delay", { min: Number(values.min_ms) || 0, max: 300_000 })} ms.
        </>
      ),
    },
    {
      setting: "slow_output",
      label: "Slow output",
      children: (
        <>
          Send {input("chunk_bytes", "Bytes per piece", { min: 1 })} bytes every
          {input("interval_ms", "Pause between pieces", { max: 60_000 })} ms.
        </>
      ),
    },
    {
      setting: "auth_failure_rate",
      label: "Failed logins",
      children: (
        <>
          Reject every login on {share("auth_failure_rate", "Share of failed logins")} % of
          connections.
        </>
      ),
    },
    {
      setting: "refuse_rate",
      label: "Refused connections",
      children: (
        <>Refuse {share("refuse_rate", "Share of refused connections")} % of connections.</>
      ),
    },
    {
      setting: "hang_rate",
      label: "Hanging connections",
      children: (
        <>
          Accept {share("hang_rate", "Share of hanging connections")} % of connections, but
          never answer.
        </>
      ),
    },
    {
      setting: "drop_rate",
      label: "Dropped sessions",
      children: (
        <>
          Drop the session partway through the output of
          {share("drop_rate", "Share of commands that drop the session")} % of commands.
        </>
      ),
    },
    {
      setting: "max_sessions",
      label: "Session limit",
      children: (
        <>
          Serve at most {input("max_sessions", "Most sessions per device")} sessions per
          device. 0 means any number.
        </>
      ),
    },
  ];
  const toggle = (setting: Setting) => {
    const next = new Set(on);
    if (!next.delete(setting)) next.add(setting);
    onChange({ ...draft, on: next });
  };
  return (
    <fieldset>
      <legend className="mb-1 font-medium">Faults</legend>
      <div className="divide-y divide-line rounded-md border border-line">
        {rows.map(({ setting, label, children }) => (
          <div key={setting} className="px-3 py-2">
            <Check
              label={label}
              checked={on.has(setting)}
              onChange={() => toggle(setting)}
            />
            {on.has(setting) && <div className="mt-1.5 pl-6 leading-8">{children}</div>}
          </div>
        ))}
      </div>
      <p className="mt-1 text-[13px] text-muted">
        What you leave off is up to other policies. Set 0 to exempt devices from a policy
        that reaches more of them.
      </p>
    </fieldset>
  );
}

export function PolicyDialog({
  policy,
  onClose,
}: {
  /** The policy to edit, or nothing for a new one. */
  policy?: PolicyDetail;
  onClose: () => void;
}) {
  const [name, setName] = useState(policy?.name ?? "");
  const [fleet, setFleet] = useState(policy?.fleet ?? false);
  const [tags, setTags] = useState(policy?.tags?.join(" ") ?? "");
  const [devices, setDevices] = useState(policy?.devices?.join(" ") ?? "");
  const [draft, setDraft] = useState(() => draftOf(policy?.faults ?? {}));
  const save = useChange((body: FaultPolicy) =>
    policy ? replacePolicy(body) : createPolicy(body),
  );
  const known = useTags().data ?? [];
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const body = {
      name: name.trim(),
      enabled: policy?.enabled ?? true,
      fleet,
      tags: words(tags),
      devices: words(devices).map(Number),
      faults: faultsOf(draft),
    };
    save.mutate(body, { onSuccess: onClose });
  };
  return (
    <Dialog
      title={policy ? `Edit fault policy ${policy.name}` : "New fault policy"}
      onClose={onClose}
    >
      <form onSubmit={submit} className="space-y-4">
        {!policy && (
          <Field label="Name" hint="It cannot be changed later.">
            <Input required value={name} onChange={(event) => setName(event.target.value)} />
          </Field>
        )}
        <FaultFields draft={draft} onChange={setDraft} />
        <fieldset className="space-y-2">
          <legend className="mb-1 font-medium">Apply to</legend>
          <Check
            label="Every device"
            checked={fleet}
            onChange={(event) => setFleet(event.target.checked)}
          />
          <Field
            label="Tags"
            hint={
              known.length > 0
                ? `In use: ${known.slice(0, 12).map(({ tag }) => tag).join(", ")}${known.length > 12 ? ", …" : ""}`
                : "No device has a tag yet."
            }
          >
            <Input value={tags} onChange={(event) => setTags(event.target.value)} />
          </Field>
          <Field
            label="Device IDs"
            hint="Easier: select devices on the Devices page and choose Faults there."
          >
            <Input
              pattern="[\d\s,;]*"
              title="Numbers, separated by spaces or commas"
              value={devices}
              onChange={(event) => setDevices(event.target.value)}
            />
          </Field>
        </fieldset>
        <Failure error={save.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button
            type="submit"
            look="primary"
            disabled={save.isPending || draft.on.size === 0}
          >
            {policy ? "Save" : "Create policy"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Applies a policy to devices that were selected elsewhere. */
export function ApplyPolicyDialog({
  ids,
  onDone,
  onClose,
}: {
  ids: number[];
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const policies = usePolicies();
  const [name, setName] = useState("");
  const change = useChange(changePolicyDevices);
  const chosen = policies.data?.find((policy) => policy.name === name);
  const apply = (add: boolean) =>
    change.mutate(
      { name, body: add ? { add: ids } : { remove: ids } },
      {
        onSuccess: () => {
          const devices = plural(ids.length, "device");
          onDone(add ? `${name} applied to ${devices}.` : `${name} removed from ${devices}.`);
          onClose();
        },
      },
    );
  const submit = (event: FormEvent) => {
    event.preventDefault();
    apply(true);
  };
  return (
    <Dialog title={`Faults for ${plural(ids.length, "device")}`} onClose={onClose}>
      {policies.data?.length === 0 ? (
        <Empty>
          There is no fault policy yet.{" "}
          <Link href="/faults/" className="text-accent hover:underline">
            Create one
          </Link>{" "}
          first.
        </Empty>
      ) : (
        <form onSubmit={submit} className="space-y-4">
          <Field label="Fault policy">
            <Select required value={name} onChange={(event) => setName(event.target.value)}>
              <option value="" disabled>
                Choose a policy
              </option>
              {policies.data?.map((policy) => (
                <option key={policy.name}>{policy.name}</option>
              ))}
            </Select>
          </Field>
          {chosen && (
            <ul className="list-disc pl-5">
              {describeFaults(chosen.faults).map(({ setting, text }) => (
                <li key={setting}>{text}</li>
              ))}
            </ul>
          )}
          {chosen && !chosen.enabled && (
            <Notice tone="warn">This policy is off. Turn it on on the Faults page.</Notice>
          )}
          <Failure error={policies.error ?? change.error} />
          <div className="flex justify-end gap-2">
            <Button onClick={onClose}>Cancel</Button>
            <Button disabled={!chosen || change.isPending} onClick={() => apply(false)}>
              Remove
            </Button>
            <Button type="submit" look="primary" disabled={!chosen || change.isPending}>
              Apply
            </Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}
