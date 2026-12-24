#!/bin/sh
# Starts the image `mocknet` with both Compose files and logs in to a device.
# Needs Linux, OpenSSH, curl, and sudo for a route to the devices in IP mode.
set -eu
cd "$(dirname "$0")/.."

askpass=$(mktemp)
trap 'rm -f "$askpass"' EXIT
printf '#!/bin/sh\necho mocknet\n' > "$askpass"
chmod +x "$askpass"

check() { # Compose file, port, address
  docker compose -f "$1" up --detach --no-build --pull never
  if ! curl --silent --show-error --fail --retry 20 --retry-delay 1 --retry-all-errors \
    --output /dev/null http://127.0.0.1:8080/; then
    docker compose -f "$1" logs
    exit 1
  fi
  if [ "$1" = compose.ip-mode.yaml ]; then
    sudo ip route replace 10.50.0.0/16 via 10.49.0.2
  fi
  SSH_ASKPASS=$askpass SSH_ASKPASS_REQUIRE=force ssh -n -p "$2" \
    -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=10 \
    "admin@$3" "show version" | tee /dev/stderr | grep -q "Cisco IOS"
  docker compose -f "$1" down --volumes
}

check compose.yaml 20000 127.0.0.1
check compose.ip-mode.yaml 22 10.50.0.1
echo "The image works in both modes."
