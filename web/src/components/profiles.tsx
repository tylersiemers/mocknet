"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { type ChangeEvent, type FormEvent, useRef, useState } from "react";

import { ApiError, message } from "@/lib/api/client";
import { plural } from "@/lib/format";
import { newProfile, parse } from "@/lib/profile-yaml";
import {
  createProfile,
  restoreProfile,
  saveProfile,
  useBuiltInProfiles,
  useChange,
  useProfiles,
} from "@/lib/queries";

import {
  Badge,
  Button,
  Card,
  CELL,
  Confirm,
  Dialog,
  Empty,
  Failure,
  Field,
  HEAD,
  Input,
  Notice,
  PageHeader,
  Select,
} from "./ui";

export function editLink(name: string): string {
  return `/profiles/edit/?name=${encodeURIComponent(name)}`;
}

function NewProfile({ onClose }: { onClose: () => void }) {
  const router = useRouter();
  const profiles = useProfiles().data ?? [];
  const [name, setName] = useState("");
  const [parent, setParent] = useState("");
  const [vendor, setVendor] = useState("");
  const [os, setOs] = useState("");
  const create = useChange(createProfile);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const fields = { name: name.trim(), parent, vendor: vendor.trim(), os: os.trim() };
    create.mutate(newProfile(fields), {
      onSuccess: (profile) => router.push(editLink(profile.name)),
    });
  };
  const hint = parent ? "Leave empty to use the parent's." : undefined;
  return (
    <Dialog title="New profile" onClose={onClose}>
      <form onSubmit={submit} className="space-y-4">
        <Field label="Name" hint="It cannot be changed later.">
          <Input
            required
            pattern=".*\S.*"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </Field>
        <Field
          label="Extends"
          hint="A profile gets everything from its parent that it does not define itself."
        >
          <Select value={parent} onChange={(event) => setParent(event.target.value)}>
            <option value="">Nothing, start with one example command</option>
            {profiles.map(({ name }) => (
              <option key={name}>{name}</option>
            ))}
          </Select>
        </Field>
        <Field label="Vendor" hint={hint}>
          <Input
            required={!parent}
            value={vendor}
            onChange={(event) => setVendor(event.target.value)}
          />
        </Field>
        <Field label="Operating system" hint={hint}>
          <Input required={!parent} value={os} onChange={(event) => setOs(event.target.value)} />
        </Field>
        <Failure error={create.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" look="primary" disabled={create.isPending}>
            Create profile
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Built-in profiles that are not there, with a way to get them back. */
function Missing() {
  const missing = useBuiltInProfiles().data?.filter(({ state }) => state === "missing");
  const restore = useChange(restoreProfile);
  if (!missing?.length) return null;
  return (
    <Card title="Deleted built-in profiles" note="Updates do not add them again">
      <Failure error={restore.error} />
      <ul>
        {missing.map(({ name }) => (
          <li
            key={name}
            className="flex items-center justify-between border-b border-line px-4 py-2 last:border-0"
          >
            {name}
            <Button
              aria-label={`Restore ${name}`}
              disabled={restore.isPending}
              onClick={() => restore.mutate(name)}
            >
              Restore
            </Button>
          </li>
        ))}
      </ul>
    </Card>
  );
}

export function Profiles() {
  const profiles = useProfiles();
  const [creating, setCreating] = useState(false);
  const [taken, setTaken] = useState<{ name: string; yaml: string }>();
  const [notice, setNotice] = useState<{ tone: "accent" | "bad"; text: string }>();
  const picker = useRef<HTMLInputElement>(null);
  const create = useChange(createProfile);
  const replace = useChange(({ name, yaml }: { name: string; yaml: string }) =>
    saveProfile(name, yaml),
  );

  const load = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    // So that picking the same file again is a change, too.
    event.target.value = "";
    if (!file) return;
    const yaml = await file.text();
    try {
      const { name } = await create.mutateAsync(yaml);
      setNotice({ tone: "accent", text: `Profile ${name} imported.` });
    } catch (error) {
      const parsed = parse(yaml);
      if (error instanceof ApiError && error.status === 409 && parsed.ok) {
        setTaken({ name: parsed.source.name, yaml });
      } else {
        setNotice({ tone: "bad", text: `${file.name}: ${message(error)}` });
      }
    }
  };

  return (
    <div className="mx-auto max-w-[1200px] space-y-4 p-5">
      <PageHeader title="Profiles">
        <input
          ref={picker}
          type="file"
          accept=".yaml,.yml"
          aria-label="Profile file"
          className="hidden"
          onChange={load}
        />
        <Button onClick={() => picker.current?.click()}>Import YAML</Button>
        <Button look="primary" onClick={() => setCreating(true)}>
          New profile
        </Button>
      </PageHeader>
      {notice && <Notice tone={notice.tone}>{notice.text}</Notice>}
      <Failure error={profiles.error} />
      <Card title={plural(profiles.data?.length ?? 0, "profile")}>
        {profiles.data?.length === 0 && <Empty>Create or import one to begin.</Empty>}
        <table className="w-full">
          <thead>
            <tr className="border-b border-line">
              <th className={`${HEAD} pl-4`}>Name</th>
              <th className={HEAD}>Origin</th>
              <th className={HEAD}>Vendor</th>
              <th className={HEAD}>Operating system</th>
              <th className={HEAD}>Extends</th>
              <th className={`${HEAD} text-right`}>Own commands</th>
              <th className={`${HEAD} pr-4 text-right`}>Devices</th>
            </tr>
          </thead>
          <tbody>
            {profiles.data?.map((profile) => (
              <tr
                key={profile.name}
                className="border-b border-line last:border-0 hover:bg-sunken"
              >
                <td className={`${CELL} py-2.5 pl-4`}>
                  <Link
                    href={editLink(profile.name)}
                    className="font-medium text-accent hover:underline"
                  >
                    {profile.name}
                  </Link>
                </td>
                <td className={CELL}>
                  {profile.origin === "own" && "Yours"}
                  {profile.origin === "built_in" && "Built-in"}
                  {profile.origin === "edited" && (
                    <>
                      Built-in <Badge tone="accent">Edited</Badge>
                    </>
                  )}
                </td>
                <td className={CELL}>{profile.vendor}</td>
                <td className={CELL}>{profile.os}</td>
                <td className={CELL}>{profile.extends}</td>
                <td className={`${CELL} text-right tabular-nums`}>{profile.commands}</td>
                <td className={`${CELL} pr-4 text-right tabular-nums`}>
                  {profile.devices > 0 ? (
                    <Link
                      href={`/devices/?profile=${encodeURIComponent(profile.name)}`}
                      className="text-accent hover:underline"
                    >
                      {profile.devices.toLocaleString("en-US")}
                    </Link>
                  ) : (
                    0
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </Card>
      <Missing />
      {creating && <NewProfile onClose={() => setCreating(false)} />}
      {taken && (
        <Confirm
          title={`Replace profile ${taken.name}?`}
          action="Replace"
          onConfirm={async () => {
            await replace.mutateAsync(taken);
            setNotice({ tone: "accent", text: `Profile ${taken.name} replaced.` });
          }}
          onClose={() => setTaken(undefined)}
        >
          There already is a profile with this name. Its devices use the new
          version from their next command on.
        </Confirm>
      )}
    </div>
  );
}
