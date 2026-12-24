"use client";

import { type FormEvent, useState } from "react";

import type { Credentials } from "@/lib/api/client";
import { placeholders, plural, words } from "@/lib/format";
import { createDevice, createDevices, useChange, useIpMode } from "@/lib/queries";

import { AddressField, CredentialFields, ProfileSelect, TagsField } from "./device-fields";
import { Button, Dialog, Failure, Field, Input } from "./ui";

type Done = (message: string) => void;

function Actions({
  busy,
  label,
  onClose,
}: {
  busy: boolean;
  label: string;
  onClose: () => void;
}) {
  return (
    <div className="flex justify-end gap-2">
      <Button onClick={onClose}>Cancel</Button>
      <Button type="submit" look="primary" disabled={busy}>
        {busy ? "Creating…" : label}
      </Button>
    </div>
  );
}

function ManyDevices({ onDone, onClose }: { onDone: Done; onClose: () => void }) {
  const [count, setCount] = useState("100");
  const [mix, setMix] = useState([{ profile: "", share: "1" }]);
  const [hostname, setHostname] = useState("sw-{site}-{n:05}");
  const [values, setValues] = useState<Record<string, string>>({ site: "ams, fra" });
  const [address, setAddress] = useState("");
  const ipMode = useIpMode();
  const [tags, setTags] = useState("");
  const [credentials, setCredentials] = useState<Credentials>({
    username: "admin",
    password: "mocknet",
  });
  const create = useChange(createDevices);

  const names = placeholders(hostname);
  const total = mix.reduce((sum, { share }) => sum + Number(share || 0), 0);
  const setRow = (index: number, change: Partial<(typeof mix)[number]>) =>
    setMix(mix.map((row, i) => (i === index ? { ...row, ...change } : row)));

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const profiles: Record<string, number> = {};
    for (const { profile, share } of mix) {
      profiles[profile] = (profiles[profile] ?? 0) + Number(share);
    }
    const body = {
      count: Number(count),
      profiles,
      hostname,
      placeholders: Object.fromEntries(
        names.map((name) => [name, words(values[name] ?? "")]),
      ),
      ...(address && (ipMode ? { first_address: address } : { first_port: Number(address) })),
      tags: words(tags),
      credentials,
    };
    create.mutate(body, {
      onSuccess: ({ created, ...at }) => {
        const range = ipMode
          ? `at ${at.first_address} to ${at.last_address}`
          : `on ports ${at.first_port} to ${at.last_port}`;
        onDone(`${plural(created, "device")} created ${range}.`);
        onClose();
      },
    });
  };
  return (
    <form onSubmit={submit} className="space-y-4">
      <div className="grid grid-cols-2 gap-3">
        <Field label="Number of devices">
          <Input
            type="number"
            min={1}
            max={10000}
            required
            value={count}
            onChange={(event) => setCount(event.target.value)}
          />
        </Field>
        <AddressField first value={address} onChange={setAddress} />
      </div>
      <fieldset className="space-y-2">
        <legend className="mb-1 font-medium">Profiles</legend>
        {mix.map((row, index) => (
          <div key={index} className="flex items-center gap-2">
            <ProfileSelect
              label={`Profile ${index + 1}`}
              value={row.profile}
              onChange={(profile) => setRow(index, { profile })}
            />
            {mix.length > 1 && (
              <>
                <Input
                  aria-label={`Share of profile ${index + 1}`}
                  type="number"
                  min={1}
                  required
                  value={row.share}
                  onChange={(event) => setRow(index, { share: event.target.value })}
                  className="max-w-20"
                />
                <span className="w-12 text-right text-muted tabular-nums">
                  {total > 0 ? Math.round((100 * Number(row.share)) / total) : 0}%
                </span>
                <Button
                  small
                  aria-label={`Remove profile ${index + 1}`}
                  onClick={() => setMix(mix.filter((_, i) => i !== index))}
                >
                  ×
                </Button>
              </>
            )}
          </div>
        ))}
        <Button
          small
          look="quiet"
          onClick={() => setMix([...mix, { profile: "", share: "1" }])}
        >
          Mix in another profile
        </Button>
      </fieldset>
      <Field
        label="Hostname pattern"
        hint="{n} is the device ID, and {n:05} pads it with zeros. Any other word in braces takes turns through the values you list."
      >
        <Input
          required
          value={hostname}
          onChange={(event) => setHostname(event.target.value)}
          className="font-mono text-[13px]"
        />
      </Field>
      {names.map((name) => (
        <Field key={name} label={`Values for {${name}}`}>
          <Input
            required
            value={values[name] ?? ""}
            onChange={(event) => setValues({ ...values, [name]: event.target.value })}
          />
        </Field>
      ))}
      <CredentialFields value={credentials} onChange={setCredentials} />
      <TagsField value={tags} onChange={setTags} />
      <Failure error={create.error} />
      <Actions busy={create.isPending} label="Create devices" onClose={onClose} />
    </form>
  );
}

function OneDevice({ onDone, onClose }: { onDone: Done; onClose: () => void }) {
  const [hostname, setHostname] = useState("");
  const [profile, setProfile] = useState("");
  const [address, setAddress] = useState("");
  const ipMode = useIpMode();
  const [tags, setTags] = useState("");
  const [credentials, setCredentials] = useState<Credentials>({
    username: "admin",
    password: "mocknet",
  });
  const create = useChange(createDevice);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const body = {
      hostname: hostname.trim(),
      profile,
      ...(address && (ipMode ? { address } : { port: Number(address) })),
      tags: words(tags),
      credentials,
    };
    create.mutate(body, {
      onSuccess: (device) => {
        const where = ipMode ? `at ${device.address}` : `on port ${device.port}`;
        onDone(`${device.hostname} created ${where}.`);
        onClose();
      },
    });
  };
  return (
    <form onSubmit={submit} className="space-y-4">
      <Field label="Hostname">
        <Input
          required
          value={hostname}
          onChange={(event) => setHostname(event.target.value)}
        />
      </Field>
      <Field label="Profile">
        <ProfileSelect value={profile} onChange={setProfile} />
      </Field>
      <AddressField value={address} onChange={setAddress} />
      <CredentialFields value={credentials} onChange={setCredentials} />
      <TagsField value={tags} onChange={setTags} />
      <Failure error={create.error} />
      <Actions busy={create.isPending} label="Create device" onClose={onClose} />
    </form>
  );
}

export function CreateDevices({
  many,
  onDone,
  onClose,
}: {
  many: boolean;
  onDone: Done;
  onClose: () => void;
}) {
  const Form = many ? ManyDevices : OneDevice;
  return (
    <Dialog title={many ? "Create many devices" : "Create a device"} onClose={onClose}>
      <Form onDone={onDone} onClose={onClose} />
    </Dialog>
  );
}
