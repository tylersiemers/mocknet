#!/bin/sh
# Starts the local image `ghcr.io/tylersiemers/mocknet` with the README's command
# and with both Compose files, and logs in to a device each time.
# Needs Linux, OpenSSH, curl, and sudo for a route to the devices in IP mode.
set -eu
cd "$(dirname "$0")/.."

askpass=$(mktemp)
trap 'rm -f "$askpass"' EXIT
printf '#!/bin/sh\necho mocknet\n' > "$askpass"
chmod +x "$askpass"

check() { # port, address
  curl --silent --show-error --fail --retry 20 --retry-delay 1 --retry-all-errors \
    --output /dev/null http://127.0.0.1:8080/
  SSH_ASKPASS=$askpass SSH_ASKPASS_REQUIRE=force ssh -n -p "$1" \
    -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=10 \
    "admin@$2" "show version" | tee /dev/stderr | grep -q "Cisco IOS"
}

echo "== The README's docker run"
# Without --rm, because Docker then removes the container only some time after
# `docker stop`, and the volume stays in use until it has.
command=$(sed -n '/^docker run/,/ghcr/p' README.md | sed 's/ --rm -it / --detach --pull never /')
eval "$command"
check 20000 127.0.0.1 || { docker logs mocknet; exit 1; }
docker stop mocknet
docker rm mocknet
docker volume rm mocknet-data

echo "== compose.yaml"
docker compose up --detach --no-build --pull never
check 20000 127.0.0.1 || { docker compose logs; exit 1; }
docker compose down --volumes

echo "== compose.ip-mode.yaml"
docker compose -f compose.ip-mode.yaml up --detach --no-build --pull never
sudo ip route replace 10.50.0.0/16 via 10.49.0.2
check 22 10.50.0.1 || { docker compose -f compose.ip-mode.yaml logs; exit 1; }
docker compose -f compose.ip-mode.yaml down --volumes

echo "The image works in all three ways."
