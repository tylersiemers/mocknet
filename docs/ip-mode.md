# IP mode

In port mode, the default, all devices share one IP address and each has its own port. In IP mode each device has its own IP address, and all use the same port, usually 22. Use it for systems that assume port 22 or tell devices apart by address.

IP mode needs Linux. On a Mac or on Windows, run it [in Docker](docker.md#ip-mode).

## Start

1. Choose an unused private network that is large enough. A /18 has room for 16,382 devices.
2. Send the whole network to this computer. The route is gone after a reboot.
   ```sh
   sudo ip route add local 10.50.0.0/16 dev lo
   ```
3. In `mocknet.yaml`, replace `listen` and `advertise` with:
   ```yaml
   ip_mode: { network: 10.50.0.0/16, port: 22 }
   ```
4. Start MockNet and connect with `ssh admin@10.50.0.1`.

Ports below 1024 are reserved for root. Either allow MockNet to use them, again after each build, with `sudo setcap cap_net_bind_service+ep target/release/mocknet-server`, or choose a higher `port`.

If the computer has an SSH server of its own on port 22, both cannot listen there. Give that server one address with `ListenAddress`, choose another `port`, or run MockNet in Docker, where it has port 22 to itself.

## Addresses

Devices get the first free addresses of the network, in the order of their IDs. To choose, set `address` for one device or `first_address` for many. The first and the last address of the network stay unused.

A device keeps its address in the database, and its port as well, so that you can switch between the modes. If you change `network`, devices whose address is not in it get a new one. Serial numbers and host keys stay the same in all of these cases.

Only IPv4 is supported.

## From other computers

Unlike port mode, which listens on 127.0.0.1 unless you change it, IP mode answers on every network interface, but only for the addresses of devices. Other computers reach them once they, or their router, send the network to the computer that runs MockNet:

```sh
sudo ip route add 10.50.0.0/16 via 192.0.2.10   # the address of that computer
```

A connection to an address without a device, or to a disabled device, is reset. MockNet has one listener for all addresses and cannot refuse connections to single ones.
