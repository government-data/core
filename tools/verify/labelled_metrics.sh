#!/usr/bin/env bash
# Verifies Traefik's and Dolt's labelled metrics ports (decision 0093, the
# user's ruling of 2026-11-30 on its Open 2), as the observability module's
# Alloy scrapes them:
#   - Traefik with this checkout's infra/traefik/internal.yml as it is (its
#     template, INTERNAL_DOMAIN given) and traefik.yml's entry points
#     internal, lakegate, metrics and metricslocal and its manual metrics
#     routing, given as flags here; the container labelled
#     qd.metrics.port=9445, qd.metrics.scheme=https as the package does;
#   - Dolt with infra/dolt/tls/entrypoint.sh and tls/config.yaml as the
#     package mounts them, labelled qd.metrics.port=11228, https;
#   - Alloy (on the host's network, as the module runs it) with the
#     discovery, relabel and scrape blocks of a grafana checkout's
#     config/alloy/config.alloy as they are (GRAFANA_DIR), its remote write
#     to a Prometheus on the host's loopback instead of Mimir.
# It shows that both are scraped up and their series land, and that
# Traefik's port refuses a client with no certificate (whatever name it
# sends) and serves one with a certificate of the CA. Both containers sit
# on one internal network. Invented names and keys only; containers and
# the network are named qs-verify-lm… and removed on exit, also on
# failure. Run it alone, with no build running.
#
#   GRAFANA_DIR=<grafana checkout> bash tools/verify/labelled_metrics.sh
set -u
export LC_ALL=C
P=qs-verify-lm
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
: "${GRAFANA_DIR:?set GRAFANA_DIR to a checkout of government-data/grafana}"
CONFIG="$GRAFANA_DIR/config/alloy/config.alloy"
TRAEFIK=${TRAEFIK_IMAGE:-traefik:v3.6.25}
DOLT=${DOLT_IMAGE:-dolthub/dolt-sql-server:2.6.1}
ALLOY=${ALLOY_IMAGE:-grafana/alloy:v1.21.3}
PROM=${PROM_IMAGE:-prom/prometheus:v3.5.0}
CURL=curlimages/curl:8.11.1
NAME=qs-verify-app
FAILED=0
D=$(mktemp -d)
chmod 755 "$D"

cleanup() {
  docker ps -aq --filter "name=^$P-" | xargs -r docker rm -f >/dev/null 2>&1
  docker network rm "$P-net" >/dev/null 2>&1
  case "$D" in /tmp/tmp.*) rm -rf -- "$D" ;; esac
}
trap cleanup EXIT

ok() { printf '[OK  ] %s\n' "$*"; }
ko() {
  printf '[FAIL] %s\n' "$*"
  FAILED=1
}
expect() { if [ "$2" = "$3" ]; then ok "$1: $3"; else ko "$1: expected '$2', got '$3'"; fi; }

# A CA, the application machine's certificate (its name and `dolt`) and a
# client's.
mkdir -p "$D/dyn" "$D/machine" "$D/client" "$D/alloy"
cert() { # name dir altnames
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$2/key.pem" \
    -subj "/CN=$1" -out "$2/req.csr" 2>/dev/null
  printf 'subjectAltName=%s\nextendedKeyUsage=serverAuth,clientAuth\n' "$3" >"$2/ext"
  openssl x509 -req -in "$2/req.csr" -CA "$D/ca.crt" -CAkey "$D/ca.key" -CAcreateserial \
    -days 1 -extfile "$2/ext" -out "$2/cert.pem" 2>/dev/null
}
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$D/ca.key" \
  -subj "/CN=qs-verify CA" -days 1 -out "$D/ca.crt" 2>/dev/null
cert "$NAME" "$D/machine" "DNS:$NAME,DNS:dolt"
cert qs-verify-client "$D/client" "DNS:qs-verify-client"
cat "$D/machine/cert.pem" "$D/machine/key.pem" >"$D/machine/machine.pem"
cp "$D/ca.crt" "$D/machine/ca.crt"
cp "$D/ca.crt" "$D/client/ca.crt"
cp "$ROOT/infra/traefik/internal.yml" "$D/dyn/internal.yml"
cp "$D/ca.crt" "$D/dyn/machines-ca.crt"
cp "$D/machine/cert.pem" "$D/dyn/internal.crt"
cp "$D/machine/key.pem" "$D/dyn/internal.key"

# Alloy's blocks as config.alloy has them; its remote write to Prometheus.
PORT=$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
APORT=$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
block() { awk -v h="$1" '$0 == h {p=1} p {print} p && /^}/ {exit}' "$CONFIG"; }
{
  block 'discovery.docker "containers" {'
  block 'discovery.relabel "labelled" {'
  block 'discovery.relabel "labelled_open" {'
  block 'prometheus.scrape "labelled_open" {' | sed 's/scrape_interval = "30s"/scrape_interval = "5s"/; s/scrape_timeout  = "10s"/scrape_timeout  = "4s"/'
  cat <<EOF
prometheus.remote_write "master" {
  external_labels = { vm = sys.env("QD_VM") }
  endpoint {
    url = "http://127.0.0.1:$PORT/api/v1/write"
  }
}
EOF
} >"$D/alloy/config.alloy"
expect "the four blocks read from config.alloy" 4 "$(grep -c '^discovery\.\|^prometheus\.scrape' "$D/alloy/config.alloy")"
chmod -R a+rX "$D"

docker network create --internal "$P-net" >/dev/null || exit 1
labels() { echo --label com.docker.compose.project=$P --label "com.docker.compose.service=$1" \
  --label "qd.metrics.port=$2" --label qd.metrics.scheme=https; }
# shellcheck disable=SC2046
docker run -d --name "$P-traefik" --network "$P-net" $(labels traefik 9445) \
  -e INTERNAL_DOMAIN="$NAME" -v "$D/dyn:/etc/traefik/dynamic:ro" "$TRAEFIK" \
  --providers.file.directory=/etc/traefik/dynamic \
  --entrypoints.internal.address=127.0.0.1:9443 --entrypoints.lakegate.address=127.0.0.1:9444 \
  --entrypoints.metrics.address=:9445 --entrypoints.metricslocal.address=127.0.0.1:9447 \
  --metrics.prometheus.manualRouting=true --metrics.prometheus.addEntryPointsLabels=true \
  --log.level=ERROR >/dev/null || exit 1
# shellcheck disable=SC2046
docker run -d --name "$P-dolt" --network "$P-net" $(labels dolt 11228) \
  -e DOLT_ROOT_PASSWORD="qs-$RANDOM$RANDOM" -e DOLT_ROOT_HOST=localhost -e DOLT_LOG_LEVEL=warning \
  -e DOLT_MAX_CONNECTIONS=20 -e QD_DOLT_TLS_SOURCE=/run/qd-node -e QD_DOLT_TLS_DIR=/run/dolt-tls \
  --tmpfs /run/dolt-tls:mode=0700 -v "$D/machine:/run/qd-node:ro" \
  -v "$ROOT/infra/dolt/tls/entrypoint.sh:/etc/qd/dolt/entrypoint.sh:ro" \
  -v "$ROOT/infra/dolt/tls/config.yaml:/etc/dolt/servercfg.d/config.yaml:ro" \
  --entrypoint tini "$DOLT" -- /etc/qd/dolt/entrypoint.sh >/dev/null || exit 1
docker run -d --name "$P-prometheus" --network host --user 65534 "$PROM" \
  --config.file=/etc/prometheus/prometheus.yml --storage.tsdb.path=/tmp/prometheus \
  --web.listen-address="127.0.0.1:$PORT" --web.enable-remote-write-receiver >/dev/null || exit 1
docker run -d --name "$P-alloy" --network host --user 0 -e QD_VM="$NAME" \
  -v /var/run/docker.sock:/var/run/docker.sock:ro -v "$D/alloy:/etc/qd-alloy:ro" \
  -v "$D/machine:/run/qd-node:ro" "$ALLOY" run --server.http.listen-addr="127.0.0.1:$APORT" \
  --storage.path=/tmp/alloy --disable-reporting /etc/qd-alloy >/dev/null || exit 1

# Traefik's port, from a container on the same network.
scrape() { # name extra curl arguments
  local host=$1
  shift
  docker run --rm --network "$P-net" -v "$D/client:/c:ro" "$CURL" -s -o /dev/null \
    -w '%{http_code}' --max-time 10 --cacert /c/ca.crt "$@" \
    --resolve "$host:9445:$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$P-traefik")" \
    "https://$host:9445/metrics" 2>/dev/null || true
}
sleep 3
expect "Traefik's port with a client certificate" 200 "$(scrape "$NAME" --cert /c/cert.pem --key /c/key.pem)"
expect "without one, under its name" 000 "$(scrape "$NAME")"
expect "without one, under another name" 000 "$(scrape other -k)"

q() { curl -fsS --get "http://127.0.0.1:$PORT/api/v1/query" --data-urlencode "query=$1"; }
value() { q "$1" 2>/dev/null | python3 -I -c 'import json,sys; r=json.load(sys.stdin)["data"]["result"]; print(r[0]["value"][1] if r else "")' 2>/dev/null; }
up_t="" up_d=""
for _ in $(seq 1 40); do
  up_t=$(value "up{job=\"traefik\",instance=\"$P\"}")
  up_d=$(value "up{job=\"dolt\",instance=\"$P\"}")
  [ "$up_t" = 1 ] && [ "$up_d" = 1 ] && break
  sleep 3
done
expect "Traefik scraped up by Alloy" 1 "$up_t"
expect "Dolt scraped up by Alloy" 1 "$up_d"
n_t=$(value "count({job=\"traefik\",instance=\"$P\",__name__=~\"traefik_.+\"})")
n_d=$(value "count({job=\"dolt\",instance=\"$P\",__name__!~\"up|scrape_.+\"})")
echo "   series: traefik_* $n_t, Dolt's $n_d; vm: $(value "count(up{vm=\"$NAME\",instance=\"$P\"})") targets"
[ "${n_t:-0}" -gt 0 ] && ok "Traefik's series in Prometheus" || ko "no Traefik series"
[ "${n_d:-0}" -gt 0 ] && ok "Dolt's series in Prometheus" || ko "no Dolt series"

if [ "$FAILED" -eq 0 ]; then echo "every check passed"; else
  docker logs "$P-alloy" 2>&1 | grep -i 'level=error\|level=warn' | tail -3
  docker logs "$P-dolt" 2>&1 | tail -3
  echo "a check failed"
  exit 1
fi
