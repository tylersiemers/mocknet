"use client";

import type { Credentials } from "@/lib/api/client";
import { useIpMode, useProfiles } from "@/lib/queries";

import { Check, Field, Input, Select } from "./ui";

/** Form fields that creating and editing devices have in common. */
export function CredentialFields({
  value,
  onChange,
}: {
  value: Credentials;
  onChange: (value: Credentials) => void;
}) {
  const any = typeof value === "string";
  return (
    <fieldset className="space-y-2">
      <legend className="mb-1 font-medium">Login</legend>
      <Check
        label="Accept any username, password or key"
        checked={any}
        onChange={(event) =>
          onChange(
            event.target.checked
              ? "accept-any"
              : { username: "admin", password: "mocknet" },
          )
        }
      />
      {!any && (
        <div className="grid grid-cols-2 gap-3">
          <Input
            aria-label="Username"
            placeholder="Username"
            autoComplete="off"
            required
            value={value.username}
            onChange={(event) => onChange({ ...value, username: event.target.value })}
          />
          <Input
            aria-label="Password"
            placeholder="Password"
            autoComplete="off"
            value={value.password}
            onChange={(event) => onChange({ ...value, password: event.target.value })}
          />
        </div>
      )}
    </fieldset>
  );
}

export function ProfileSelect({
  value,
  onChange,
  label,
  id,
}: {
  value: string;
  onChange: (value: string) => void;
  /** Where no `Field` names it. */
  label?: string;
  id?: string;
}) {
  const profiles = useProfiles();
  return (
    <Select
      id={id}
      aria-label={label}
      required
      value={value}
      onChange={(event) => onChange(event.target.value)}
    >
      <option value="" disabled>
        Choose a profile
      </option>
      {profiles.data?.map(({ name }) => (
        <option key={name}>{name}</option>
      ))}
    </Select>
  );
}

export function TagsField({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <Field label="Tags" hint="Separated by spaces or commas.">
      <Input value={value} onChange={(event) => onChange(event.target.value)} />
    </Field>
  );
}

/**
 * The port or, in IP mode, the IP address of a device. An empty field leaves
 * the choice to MockNet.
 */
export function AddressField({
  first,
  value,
  onChange,
  required,
}: {
  /** Whether it is the first of several. */
  first?: boolean;
  value: string;
  onChange: (value: string) => void;
  required?: boolean;
}) {
  const ipMode = useIpMode();
  const what = ipMode ? "address" : "port";
  const label = first ? `First ${what}` : ipMode ? "Address" : "Port";
  const limits = ipMode
    ? { pattern: "\\d+(\\.\\d+){3}", title: "An IPv4 address" }
    : { type: "number", min: 1, max: 65535 };
  return (
    <Field label={label}>
      <Input
        {...limits}
        required={required}
        placeholder={required ? "" : "Next free"}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </Field>
  );
}
