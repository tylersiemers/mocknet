# Scale

`mocknet-bench` opens many SSH sessions to a MockNet server and measures logins, memory use and response times. `mocknet-10k.yaml` defines 10,000 devices, a mix of all three vendors, on ports 20000 to 29999.

```sh
cargo build --release
ulimit -n 20064      # see "Open files"
target/release/mocknet-bench --server target/release/mocknet-server --config mocknet-10k.yaml
```

It starts the server, logs in to every device at once, leaves the sessions idle for 10 seconds, checks that all of them still answer, and then has 5,000 of them send one command per second for 30 seconds. With `--create 127.0.0.1:8080` and a configuration file without devices, it creates the devices through the API first and measures that. `--help` lists the options. Without `--server` it connects to a server that is already running; `--pid` then says whose memory to read, which works on Linux only.

A response time runs from the moment a command is due until the prompt is back. A stall in the server or the client therefore counts in full.

## Results

Measured on 2026-12-24 for milestone 4, on a **4-core**, 16 GB Linux virtual machine (Intel Xeon, 2.1 GHz). The targets are defined for 8 cores. The client ran on the same 4 cores, so the server had less than the whole machine.

| Target | Goal | Measured |
|---|---|---|
| Devices defined and reachable | 10,000 | 10,000 (1) |
| Concurrent open SSH sessions | 10,000 | 10,000 (1) |
| Server memory, all sessions idle | under 2 GB | 0.38 GB |
| Response time, 5,000 active sessions | p99 under 50 ms | p99 2.6 ms, slowest 47.6 ms |
| Server startup, 10,000 devices | under 5 s | 0.4 s, or 0.7 s when it first fills the database |
| Creating 10,000 devices through the API | under 10 s | 0.8 s in one bulk request |

(1) Not in the same run. The machine allows 20,000 open files and that limit could not be raised, while 10,000 listeners with 10,000 sessions need slightly more. One run had 10,000 devices and 9,900 sessions, and another, for milestone 3, had 9,900 devices and 10,000 sessions. For milestone 3, the 100 devices that the first run did not log in to were checked separately.

The memory, response time, startup and creation rows give the worst of three runs with 9,900 sessions on 10,000 devices, at 5,000 commands per second. In all of them every login and command succeeded. Further measurements:

- 9,900 simultaneous logins took 2.5 to 2.7 seconds, 3,700 to 4,000 per second.
- Changing a profile that 6,000 devices use took 38 to 48 ms while 5,000 sessions sent commands, whose p99 response time stayed at 2.6 ms.
- Deleting all 10,000 devices took 0.6 seconds.

Measured for milestone 3 and not repeated since:

- 5,000 sessions sending 25,000 commands per second had a p99 of 3.6 ms.
- 100 clients that sent commands without reading the answers added 9 MiB to the server's memory.

## Connection storms

`max_concurrent_handshakes` in the configuration file limits how many key exchanges run at once. The default is 256. Further connections wait in order.

The limit keeps established sessions responsive. For milestone 3, with 2,000 active sessions while 7,000 more logged in, their p99 response time was 60 ms with the default and 239 ms without a limit. The logins took about 2 seconds either way. Two copies of the client competed for the CPU here, so these times are pessimistic.

A connection gives up its place after one second even if its key exchange is not finished, so stalled clients cannot block others for long. It is not disconnected.

## Open files

Every listener and every session takes one file descriptor, so 10,000 devices with one session each need a limit of at least 20,064. MockNet raises its own limit as far as the system allows. If that is not enough, it says at startup what to change. It refuses to start only if the devices could not even listen.
