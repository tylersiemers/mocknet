"use client";

import { useState } from "react";

import type { FaultCounts, PolicyDetail } from "@/lib/api/client";
import { describeFaults, describeTarget } from "@/lib/faults";
import { number, plural } from "@/lib/format";
import {
  deletePolicy,
  replacePolicy,
  restartFaults,
  useChange,
  useInjectedFaults,
  usePolicies,
} from "@/lib/queries";

import { PolicyDialog } from "./fault-dialogs";
import {
  Badge,
  Button,
  Card,
  CELL,
  classes,
  Confirm,
  Empty,
  Failure,
  HEAD,
  PageHeader,
} from "./ui";

const COUNTS: { key: keyof FaultCounts; label: string }[] = [
  { key: "connections_refused", label: "Connections refused" },
  { key: "connections_hung", label: "Connections left hanging" },
  { key: "logins_rejected", label: "Logins rejected" },
  { key: "sessions_dropped", label: "Sessions dropped" },
  { key: "over_session_limit", label: "Over the session limit" },
];

function Injected() {
  const counts = useInjectedFaults();
  const restart = useChange(restartFaults);
  return (
    <Card
      title="Injected so far"
      note="Since MockNet started. Closed ports, delays and slow output are not counted."
      actions={
        <Button
          small
          disabled={restart.isPending}
          title="The next connections meet the same faults as the first ones after a start"
          onClick={() => restart.mutate(undefined)}
        >
          {restart.isSuccess ? "Random faults start over" : "Repeat random faults"}
        </Button>
      }
    >
      <Failure error={counts.error ?? restart.error} />
      <dl className="grid grid-cols-2 gap-x-4 gap-y-3 p-4 sm:grid-cols-5">
        {COUNTS.map(({ key, label }) => (
          <div key={key}>
            <dt className="text-[13px] text-muted">{label}</dt>
            <dd className="text-xl font-semibold tabular-nums">
              {counts.data ? number(counts.data[key]) : "–"}
            </dd>
          </div>
        ))}
      </dl>
    </Card>
  );
}

export function Faults() {
  const policies = usePolicies();
  const [editing, setEditing] = useState<{ policy?: PolicyDetail }>();
  const [removing, setRemoving] = useState<PolicyDetail>();
  const save = useChange(replacePolicy);
  const remove = useChange(deletePolicy);
  const toggle = ({ name, enabled, fleet, tags, devices, faults }: PolicyDetail) =>
    save.mutate({ name, enabled: !enabled, fleet, tags, devices, faults });
  return (
    <div className="mx-auto max-w-[1200px] space-y-4 p-5">
      <PageHeader title="Faults">
        <Button look="primary" onClick={() => setEditing({})}>
          New policy
        </Button>
      </PageHeader>
      <Failure error={policies.error ?? save.error} />
      <Card
        title={plural(policies.data?.length ?? 0, "fault policy", "fault policies")}
        note="A policy for a device wins over one for its tags, and that over one for every device."
      >
        {policies.data?.length === 0 ? (
          <Empty>Every device answers quickly and correctly. Create a policy to change that.</Empty>
        ) : (
          <table className="w-full">
            <thead>
              <tr className="border-b border-line">
                <th className={`${HEAD} pl-4`}>Name</th>
                <th className={HEAD}>What happens</th>
                <th className={HEAD}>Applies to</th>
                <th className={`${HEAD} text-right`}>Devices</th>
                <th className={HEAD}>State</th>
                <th className={HEAD} />
              </tr>
            </thead>
            <tbody>
              {policies.data?.map((policy) => (
                <tr
                  key={policy.name}
                  className={classes(
                    "border-b border-line align-top last:border-0",
                    !policy.enabled && "text-muted",
                  )}
                >
                  <td className={`${CELL} py-2.5 pl-4 font-medium break-words`}>{policy.name}</td>
                  <td className={`${CELL} py-2.5`}>
                    <ul>
                      {describeFaults(policy.faults).map(({ setting, text }) => (
                        <li key={setting}>{text}</li>
                      ))}
                    </ul>
                  </td>
                  <td className={`${CELL} py-2.5 break-words`}>{describeTarget(policy)}</td>
                  <td className={`${CELL} py-2.5 text-right tabular-nums`}>
                    {policy.reaches.toLocaleString("en-US")}
                  </td>
                  <td className={`${CELL} py-2.5`}>
                    {policy.enabled ? <Badge tone="warn">On</Badge> : <Badge>Off</Badge>}
                  </td>
                  <td className={`${CELL} pr-4 text-right whitespace-nowrap`}>
                    <Button
                      small
                      look="quiet"
                      disabled={save.isPending}
                      onClick={() => toggle(policy)}
                    >
                      {policy.enabled ? "Turn off" : "Turn on"}
                    </Button>
                    <Button small look="quiet" onClick={() => setEditing({ policy })}>
                      Edit
                    </Button>
                    <Button small look="quiet" onClick={() => setRemoving(policy)}>
                      Delete
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Card>
      <Injected />
      {editing && (
        <PolicyDialog policy={editing.policy} onClose={() => setEditing(undefined)} />
      )}
      {removing && (
        <Confirm
          title={`Delete fault policy ${removing.name}?`}
          action="Delete"
          onConfirm={() => remove.mutateAsync(removing.name)}
          onClose={() => setRemoving(undefined)}
        >
          Its faults stop at once. To keep it for later, turn it off instead.
        </Confirm>
      )}
    </div>
  );
}
