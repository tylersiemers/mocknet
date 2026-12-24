"use client";

import { useQueryClient } from "@tanstack/react-query";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { type FormEvent, useState } from "react";

import type {
  Command,
  DeviceActivity,
  DeviceDetail as Device,
  EffectiveCommand,
} from "@/lib/api/client";
import { describeFaults } from "@/lib/faults";
import { ago, isRegex, modesText, patternText, sshCommand, words } from "@/lib/format";
import {
  addDeviceCommand,
  deleteDevices,
  updateDevice,
  useChange,
  useDevice,
  useDeviceActivity,
  useDevicePreview,
  useEffectiveCommands,
  useIpMode,
  useProfileChain,
} from "@/lib/queries";

import { CommandDialog } from "./command-dialog";
import { AddressField, CredentialFields, ProfileSelect, TagsField } from "./device-fields";
import { Terminal } from "./terminal";
import {
  Badge,
  Button,
  Card,
  CELL,
  Check,
  Confirm,
  CopyButton,
  Dialog,
  Empty,
  Failure,
  Field,
  HEAD,
  Input,
  PageHeader,
} from "./ui";

function Settings({ device, onClose }: { device: Device; onClose: () => void }) {
  const [hostname, setHostname] = useState(device.hostname);
  const ipMode = useIpMode();
  const [typed, setTyped] = useState<string>();
  const address = typed ?? (ipMode ? device.address : String(device.port));
  const [profile, setProfile] = useState(device.profile);
  const [credentials, setCredentials] = useState(device.credentials);
  const [tags, setTags] = useState(device.tags.join(" "));
  const [enabled, setEnabled] = useState(device.enabled);
  const save = useChange((update: Parameters<typeof updateDevice>[1]) =>
    updateDevice(device.id, update),
  );
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const update = {
      hostname: hostname.trim(),
      ...(ipMode ? { address } : { port: Number(address) }),
      profile,
      credentials,
      tags: words(tags),
      enabled,
    };
    save.mutate(update, { onSuccess: onClose });
  };
  return (
    <Dialog title={`Edit ${device.hostname}`} onClose={onClose}>
      <form onSubmit={submit} className="space-y-4">
        <Field label="Hostname">
          <Input
            required
            value={hostname}
            onChange={(event) => setHostname(event.target.value)}
          />
        </Field>
        <AddressField required value={address} onChange={setTyped} />
        <Field label="Profile">
          <ProfileSelect value={profile} onChange={setProfile} />
        </Field>
        <CredentialFields value={credentials} onChange={setCredentials} />
        <TagsField value={tags} onChange={setTags} />
        <Check
          label="Enabled. A disabled device refuses connections."
          checked={enabled}
          onChange={(event) => setEnabled(event.target.checked)}
        />
        <Failure error={save.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" look="primary" disabled={save.isPending}>
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function Connection({ device }: { device: Device }) {
  const { credentials } = device;
  const command = sshCommand(device);
  const facts = [
    ["Address", `${device.address}, port ${device.port}`],
    [
      "Login",
      typeof credentials === "string"
        ? "Any username, password or key"
        : `${credentials.username} / ${credentials.password || "(empty password)"}`,
    ],
    ["System", `${device.vendor} ${device.os}`],
  ];
  return (
    <Card title="Connection">
      <div className="space-y-3 p-4">
        <div className="flex items-center gap-2 rounded-md bg-sunken p-2 pl-3">
          <code className="min-w-0 flex-1 font-mono text-[13px] break-all">{command}</code>
          <CopyButton text={command} />
        </div>
        <dl className="grid grid-cols-[6rem_minmax(0,1fr)] gap-y-1">
          {facts.map(([name, value]) => (
            <div key={name} className="contents">
              <dt className="text-muted">{name}</dt>
              <dd className="break-words">{value}</dd>
            </div>
          ))}
          <dt className="text-muted">Profile</dt>
          <dd>
            <Link
              href={`/profiles/edit/?name=${encodeURIComponent(device.profile)}`}
              className="text-accent hover:underline"
            >
              {device.profile}
            </Link>
          </dd>
          <dt className="text-muted">Tags</dt>
          <dd className="flex flex-wrap gap-1">
            {device.tags.length === 0 && "None"}
            {device.tags.map((tag) => (
              <Badge key={tag}>{tag}</Badge>
            ))}
          </dd>
        </dl>
      </div>
    </Card>
  );
}

function DeviceFaults({ device: { faults } }: { device: Device }) {
  const rows = describeFaults(faults.faults);
  // Without any, the page of an ordinary device needs no extra card.
  if (rows.length === 0) return null;
  return (
    <Card title="Faults" note="What fault policies do to this device">
      <table className="w-full">
        <tbody>
          {rows.map(({ setting, text }) => (
            <tr key={setting} className="border-b border-line last:border-0">
              <td className={`${CELL} pl-4`}>{text}</td>
              <td className={`${CELL} pr-4 text-right`}>
                <Link href="/faults/" className="text-accent hover:underline">
                  {faults.from[setting]}
                </Link>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </Card>
  );
}

function Variables({ device }: { device: Device }) {
  const [editing, setEditing] = useState<{ name: string; value: string; isNew: boolean }>();
  const save = useChange((variables: Record<string, string>) =>
    updateDevice(device.id, { variables }),
  );
  const names = Object.keys(device.values);
  const close = () => {
    setEditing(undefined);
    save.reset();
  };
  const reset = (name: string) => {
    const rest = Object.entries(device.variables).filter(([key]) => key !== name);
    save.mutate(Object.fromEntries(rest));
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!editing) return;
    const variables = { ...device.variables, [editing.name.trim()]: editing.value };
    save.mutate(variables, { onSuccess: close });
  };
  return (
    <Card
      title="Variables"
      note="What output can refer to"
      actions={
        <Button small onClick={() => setEditing({ name: "", value: "", isNew: true })}>
          Add variable
        </Button>
      }
    >
      {!editing && save.error && (
        <div className="p-3">
          <Failure error={save.error} />
        </div>
      )}
      <table className="w-full table-fixed">
        <tbody>
          {names.map((name) => {
            const own = name in device.variables;
            // MockNet sets these two from the device itself.
            const fixed = name === "hostname" || name === "device_id";
            return (
              <tr key={name} className="border-b border-line last:border-0">
                <th className={`${CELL} w-1/4 truncate pl-4 text-left font-mono text-[13px] font-normal`}>
                  {name}
                </th>
                <td className={`${CELL} font-mono text-[13px] break-words whitespace-pre-wrap`}>
                  {device.values[name]} {own && <Badge tone="accent">Set here</Badge>}
                </td>
                <td className={`${CELL} w-32 pr-4 text-right`}>
                  {own && (
                    <Button
                      small
                      look="quiet"
                      disabled={save.isPending}
                      onClick={() => reset(name)}
                    >
                      Reset
                    </Button>
                  )}
                  {!fixed && (
                    <Button
                      small
                      look="quiet"
                      aria-label={`Edit variable ${name}`}
                      onClick={() =>
                        setEditing({ name, value: device.values[name], isNew: false })
                      }
                    >
                      Edit
                    </Button>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {editing && (
        <Dialog
          title={editing.isNew ? "Add a variable" : `Variable ${editing.name}`}
          onClose={close}
        >
          <form onSubmit={submit} className="space-y-4">
            {editing.isNew && (
              <Field label="Name">
                <Input
                  required
                  pattern="[A-Za-z_][A-Za-z0-9_]*"
                  title="Letters, digits and underscores"
                  value={editing.name}
                  onChange={(event) => setEditing({ ...editing, name: event.target.value })}
                />
              </Field>
            )}
            <Field label="Value on this device">
              <Input
                value={editing.value}
                onChange={(event) => setEditing({ ...editing, value: event.target.value })}
              />
            </Field>
            <Failure error={save.error} />
            <div className="flex justify-end gap-2">
              <Button onClick={close}>Cancel</Button>
              <Button type="submit" look="primary" disabled={save.isPending}>
                Save
              </Button>
            </div>
          </form>
        </Dialog>
      )}
    </Card>
  );
}

type Editing = { command: Command; index?: number };

function Commands({ device }: { device: Device }) {
  const effective = useEffectiveCommands(device.id);
  const [editing, setEditing] = useState<Editing>();
  const [removing, setRemoving] = useState<number>();
  const save = useChange((commands: Command[]) => updateDevice(device.id, { commands }));
  const add = useChange((command: Command) => addDeviceCommand(device.id, command));

  const rows = effective.data ?? [];
  const own = rows.filter((row) => !row.profile);
  const inherited = rows.filter((row) => row.profile);
  const store = (command: Command) => {
    const index = editing?.index;
    if (index === undefined) return add.mutateAsync(command);
    return save.mutateAsync(device.commands.map((old, i) => (i === index ? command : old)));
  };
  const cells = ({ command }: EffectiveCommand) => (
    <>
      <td className={`${CELL} pl-4 font-mono text-[13px] break-all`}>
        {patternText(command.match)}{" "}
        {isRegex(command.match) && <Badge>regex</Badge>}
      </td>
      <td className={`${CELL} min-w-28`}>{modesText(command)}</td>
    </>
  );
  return (
    <>
      <Card
        title="Custom commands"
        note="Only on this device. They win over the profile's."
        actions={
          <Button
            small
            onClick={() => setEditing({ command: { match: "", output: "" } })}
          >
            Add command
          </Button>
        }
      >
        {own.length === 0 ? (
          <Empty>This device answers like every other device of its profile.</Empty>
        ) : (
          <table className="w-full">
            <tbody>
              {own.map((row, index) => (
                <tr key={index} className="border-b border-line last:border-0">
                  {cells(row)}
                  <td className={`${CELL} pr-4 text-right whitespace-nowrap`}>
                    <Button
                      small
                      look="quiet"
                      onClick={() => setEditing({ command: row.command, index })}
                    >
                      Edit
                    </Button>
                    <Button small look="quiet" onClick={() => setRemoving(index)}>
                      Delete
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Card>
      <Card title="Commands from the profile">
        <Failure error={effective.error} />
        <table className="w-full">
          <thead>
            <tr className="border-b border-line">
              <th className={`${HEAD} pl-4`}>Command</th>
              <th className={HEAD}>Works in</th>
              <th className={HEAD}>Profile</th>
              <th className={HEAD} />
            </tr>
          </thead>
          <tbody>
            {inherited.map((row, index) => (
              <tr
                key={index}
                className={`border-b border-line last:border-0 ${row.overridden ? "text-muted" : ""}`}
              >
                {cells(row)}
                <td className={`${CELL} whitespace-nowrap`}>{row.profile}</td>
                <td className={`${CELL} pr-4 text-right`}>
                  {row.overridden ? (
                    <Badge tone="warn">
                      Overridden by {row.overridden_by ?? "a custom command"}
                    </Badge>
                  ) : (
                    <Button
                      small
                      look="quiet"
                      onClick={() => setEditing({ command: row.command })}
                    >
                      Override
                    </Button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </Card>
      {editing && (
        <CommandDialog
          title={
            editing.index === undefined
              ? `Add a command to ${device.hostname}`
              : `Edit a command of ${device.hostname}`
          }
          profile={device.profile}
          deviceId={device.id}
          initial={editing.command}
          save={store}
          onClose={() => setEditing(undefined)}
        />
      )}
      {removing !== undefined && (
        <Confirm
          title="Delete this custom command?"
          action="Delete"
          onConfirm={() => save.mutateAsync(device.commands.filter((_, i) => i !== removing))}
          onClose={() => setRemoving(undefined)}
        >
          The device then answers <code>{patternText(device.commands[removing].match)}</code>{" "}
          like its profile does.
        </Confirm>
      )}
    </>
  );
}

function TryIt({ device }: { device: Device }) {
  const [text, setText] = useState("show version");
  const [mode, setMode] = useState<string>();
  const [sent, setSent] = useState<{ command: string; mode?: string }>();
  const preview = useDevicePreview(device.id, sent);
  const chain = useProfileChain(device.profile).data ?? [];
  const modes = [...new Set(chain.flatMap(({ source }) => Object.keys(source.modes ?? {})))];
  const submit = (event: FormEvent) => {
    event.preventDefault();
    setSent({ command: text, mode });
  };
  return (
    <Card title="Try a command">
      <div className="space-y-3 p-4">
        <form onSubmit={submit} className="flex gap-2">
          <Input
            aria-label="Command"
            value={text}
            onChange={(event) => setText(event.target.value)}
            className="font-mono text-[13px]"
          />
          <select
            aria-label="Mode"
            value={mode ?? ""}
            onChange={(event) => setMode(event.target.value || undefined)}
            className="rounded-md border border-line-strong bg-surface px-2"
          >
            <option value="">After login</option>
            {modes.map((mode) => (
              <option key={mode}>{mode}</option>
            ))}
          </select>
          <Button type="submit">Run</Button>
        </form>
        {sent && (
          <Terminal command={sent.command} preview={preview.data} error={preview.error} />
        )}
      </div>
    </Card>
  );
}

const KINDS: Record<
  DeviceActivity["kind"],
  { text: string; tone: "neutral" | "good" | "bad" | "warn" }
> = {
  logged_in: { text: "Login", tone: "good" },
  login_failed: { text: "Failed login", tone: "bad" },
  logged_out: { text: "Logout", tone: "neutral" },
  command: { text: "Command", tone: "neutral" },
  unmatched_command: { text: "Unmatched", tone: "warn" },
  fault: { text: "Fault", tone: "warn" },
};

function Activity({ id }: { id: number }) {
  const activity = useDeviceActivity(id);
  const rows = activity.data ?? [];
  return (
    <Card title="Recent activity" note="The last 20 events">
      {rows.length === 0 ? (
        <Empty>Nothing since MockNet started.</Empty>
      ) : (
        <ul className="py-1">
          {rows.map(({ time_ms, kind, text }, index) => (
            <li
              key={index}
              className="grid grid-cols-[5.5rem_6rem_minmax(0,1fr)] items-baseline gap-2 px-4 py-1"
            >
              <span className="text-[13px] text-muted">
                {ago(time_ms, activity.dataUpdatedAt)}
              </span>
              <span>
                <Badge tone={KINDS[kind].tone}>{KINDS[kind].text}</Badge>
              </span>
              <span className="font-mono text-[13px] break-all">{text}</span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

function Loaded({ device }: { device: Device }) {
  const router = useRouter();
  const client = useQueryClient();
  const [open, setOpen] = useState<"edit" | "delete">();
  const close = () => setOpen(undefined);
  const update = useChange((enabled: boolean) => updateDevice(device.id, { enabled }));
  return (
    <div className="mx-auto max-w-[1600px] space-y-4 p-5">
      <PageHeader
        title={<span className="font-mono">{device.hostname}</span>}
        note={
          <span className="flex items-center gap-2">
            Device {device.id}
            {device.enabled ? (
              <Badge tone="good">Enabled</Badge>
            ) : (
              <Badge tone="warn">Disabled</Badge>
            )}
            {device.has_faults && <Badge tone="warn">Faults</Badge>}
          </span>
        }
      >
        <Button disabled={update.isPending} onClick={() => update.mutate(!device.enabled)}>
          {device.enabled ? "Disable" : "Enable"}
        </Button>
        <Button onClick={() => setOpen("edit")}>Edit</Button>
        <Button look="danger" onClick={() => setOpen("delete")}>
          Delete
        </Button>
      </PageHeader>
      <Failure error={update.error} />
      <div className="grid items-start gap-4 lg:grid-cols-2">
        <div className="min-w-0 space-y-4">
          <Connection device={device} />
          <DeviceFaults device={device} />
          <TryIt device={device} />
          <Activity id={device.id} />
        </div>
        <div className="min-w-0 space-y-4">
          <Commands device={device} />
          <Variables device={device} />
        </div>
      </div>
      {open === "edit" && <Settings device={device} onClose={close} />}
      {open === "delete" && (
        <Confirm
          title={`Delete ${device.hostname}?`}
          action="Delete"
          onConfirm={async () => {
            await deleteDevices([device.id]);
            // Not invalidated: this page would ask for the deleted device.
            client.removeQueries({ queryKey: ["devices"] });
            router.replace("/devices/");
          }}
          onClose={close}
        >
          Its sessions are dropped, and its custom commands are lost. This cannot
          be undone.
        </Confirm>
      )}
    </div>
  );
}

export function DeviceDetail() {
  const id = Number(useSearchParams().get("id"));
  const device = useDevice(id);
  if (device.data) return <Loaded key={id} device={device.data} />;
  return (
    <div className="p-5">
      {device.error ? <Failure error={device.error} /> : <Empty>Loading…</Empty>}
    </div>
  );
}
