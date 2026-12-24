# Docker

This is the easiest way to run MockNet. The image contains the server, the web UI and the built-in profiles. It is published as `ghcr.io/tylersiemers/mocknet`, for Intel/AMD and ARM, and always matches the `main` branch. The quick start in the [README](../README.md#quick-start) runs it with a single command. The Compose files described here are in this repository, so clone it first.

To update, run `docker compose pull`. To build the image yourself, for example after changing the code, add `--build` to `docker compose up`. That needs nothing but Docker and takes some minutes the first time.

## Port mode

```sh
docker compose up
```

The web UI is at <http://127.0.0.1:8080>, and there are ten devices from port 20000: `ssh -p 20000 admin@127.0.0.1`, password `mocknet`. Only this computer can reach them. That is also why you can ignore the warning at startup that the API has no login, unless you change the ports in `compose.yaml`.

**More devices:** Docker has to publish every port. [compose.yaml](../compose.yaml) publishes 20000 to 20099, which is enough for 100 devices. For more, name the range:

```sh
MOCKNET_PORTS=20000-20999 docker compose up
```

Docker needs time and memory for each published port. For thousands of devices, use IP mode or, on Linux, run MockNet with `network_mode: host`, which needs no published ports.

**Your data:** profiles and devices are in the volume `data` and survive an update, which [also updates the built-in profiles](profiles.md#built-in-profiles-and-updates). `docker compose down -v` deletes them.

**Your configuration:** mount it over the one [in the image](../docker/mocknet.yaml), in `compose.yaml` under `volumes`:

```yaml
      - ./my-mocknet.yaml:/etc/mocknet/mocknet.yaml:ro
```

## IP mode

```sh
docker compose -f compose.ip-mode.yaml up
```

This gives devices the addresses 10.50.0.1, 10.50.0.2 and so on, all on port 22. The container runs as root with the capability `NET_ADMIN`, which it needs to add a route inside its own network. The web UI is at <http://127.0.0.1:8080> again, so stop the port mode container first.

How clients reach the devices depends on where they run:

- **On a Linux host:** send the network to the container, then `ssh admin@10.50.0.1`.
  ```sh
  sudo ip route add 10.50.0.0/16 via 10.49.0.2
  ```
- **In a container:** share the network of the MockNet container. This also works on a Mac and on Windows, where the host itself cannot reach the devices.
  ```sh
  docker run --rm -it --network container:mocknet-ip-mocknet-1 alpine \
    sh -c 'apk add -q openssh-client && ssh admin@10.50.0.1'
  ```
  For a system under test in the same Compose file, that is `network_mode: "service:mocknet"`. It must not use the ports 22 and 8080 itself.
- **In a container with its own network:** connect it to `mocknet-ip_default`, give it `NET_ADMIN`, and run `ip route add 10.50.0.0/16 via 10.49.0.2` in it.

To use another network, change it in both `compose.ip-mode.yaml` and [docker/ip-mode.yaml](../docker/ip-mode.yaml).

## Open files

Every device takes one open file in port mode, and every session takes one in both modes. Docker usually allows far more than 10,000 devices need. If not, MockNet says so when it starts, and `ulimits` in the Compose file raises the limit.
