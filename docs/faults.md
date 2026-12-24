# Faults and delays

A fault policy makes devices slow or unreliable, to see how the system under test copes. Create policies on the *Faults* page of the web UI, or through the API. They take effect at once: new connections meet the new faults, and open sessions do so with their next command.

| Setting | Effect |
|---|---|
| `delay` | Waits `min_ms` to `max_ms` before answering each command. Equal values make the delay fixed. The echo of the command is not held back. |
| `slow_output` | Sends output in pieces of `chunk_bytes`, with a pause of `interval_ms` between them. |
| `auth_failure_rate` | Share of connections on which every login is rejected, even with the right password. |
| `refuse_rate` | Share of connections that are refused, see [below](#refused-connections). |
| `hang_rate` | Share of connections that are accepted and then never answered. They end when the client gives up, or after an hour. |
| `drop_rate` | Share of commands during whose output the connection is dropped. Commands that print nothing never drop it. |
| `max_sessions` | Connections that a device serves at once. It closes further ones right away. |

Rates go from 0 to 1 in the API and from 0 to 100 % in the web UI.

```sh
API=http://127.0.0.1:8080/api/v1
curl -X POST $API/faults/policies -H 'content-type: application/json' -d '{
  "name": "slow lab",
  "tags": ["lab"],
  "faults": { "delay": { "min_ms": 200, "max_ms": 2000 }, "drop_rate": 0.02 }
}'
```

## Which devices

A policy applies to the whole fleet (`"fleet": true`), to devices with one of its `tags`, to single `devices` by ID, or to any mix of these. In the web UI, select devices on the *Devices* page and choose *Faults* to add them to a policy.

If several policies reach a device, each setting comes from the nearest policy that has it:

1. policies that name the device
2. policies that name one of its tags
3. policies for the fleet

Among equals, the first by name wins. To exempt a device from a wider policy, give it a policy of its own that sets the same fault to 0. The page of a device shows what applies to it and why.

## Repeatable

Random faults look random but follow from the `seed` in the configuration file. The choice for a connection depends on the seed, the device, and how many connections that device had before. For a delay or a drop, the number of the command on that connection counts, too. What happens on other devices or connections makes no difference.

The count of connections starts over when MockNet starts and when a device is disabled and enabled again. `POST /faults/restart`, or *Repeat random faults* in the web UI, starts it over for every device, to run the same test again.

Every connection counts, also a port scan that never logs in. If a client opens several connections to one device at the same moment, the order in which they arrive decides which is which.

## Refused connections

With a `refuse_rate` of 1 in port mode, MockNet closes the device's port, so clients get a real "connection refused". Open sessions stay.

In every other case MockNet has to accept a connection before it can decide, so it resets the connection at once. Clients connect and then see "connection reset by peer". This applies to rates below 1, and to IP mode, where all devices share one listener. Disabled devices behave the same way.

## What was injected

The *Faults* page, `GET /faults/injected` and the Prometheus metric `mocknet_faults_injected_total` count refused, hanging and dropped connections, rejected logins, and connections over the session limit. The recent activity of a device lists them, too. Delays and slow output are not counted, and neither are attempts to reach a closed port, which MockNet does not see.

Response times on the dashboard include injected delays, because they show what clients experience.
