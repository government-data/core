#!/bin/sh
# Joins this server to a Quality Data installation with a machine role an
# installed module declares (decisions 0029 and 0066; quality-sdk decision
# 0013 and its ruling R3 of 2026-11-29). Settings → Machines shows the
# command that downloads it, checks its SHA-256 and runs it; run it as that
# command says, as root:
#
#   sh qd-join.sh --url 'https://<domain>' --internal-url 'https://<master>/api' \
#     --role ROLE --ca-sha256 '<the CA's SHA-256>' --token 'qdj_…' [--name NAME] \
#     [--pin 'sha256//<key pin>']
#
# What it does, in this order, and nothing before its checks pass:
#   1. checks what it needs: root, curl, sha256sum, base64, systemd, Docker
#      and its compose plugin (the role's services run on this host's
#      Docker), and that the master's internal name resolves here;
#   2. downloads the installation's CA and checks its SHA-256 (of its DER)
#      against --ca-sha256: another CA stops it before the token is sent;
#   3. downloads the node agent, qd-node, from the installation and checks
#      it against the SHA-256 this script names (QD_NODE_SHA256 below,
#      filled in by the installation that serves this script, so the
#      command's one hash of the script covers it);
#   4. writes /usr/local/bin/qd-node (0755), its directory /var/lib/qd-node
#      (0700, with the CA), /etc/qd-node/token (0600; the agent deletes it
#      once joined), /etc/qd-node/qd-node.env and the systemd unit
#      qd-node.service, each written aside and renamed; the agent serves
#      its metrics on 127.0.0.1:9465 alone (mutual TLS, decision 0102),
#      for the observability module's Alloy on this host; and a cap of
#      200 MB on the systemd journal (/etc/systemd/journald.conf.d/qd.conf,
#      sdk decision 0027): the node agent logs to journald, and the journal
#      is only a buffer until Alloy ships its lines to the lake's Loki;
#   5. restarts journald when that cap was new or changed, and starts the
#      unit: the agent joins with the token and the machine
#      waits, pending, for a person to approve it in Settings → Machines;
#      once approved it gets its role's files, values and images from the
#      installation (QD_REGISTRY_PULL=on) and starts the role's services.
#
# The token is sent only to a server authenticated by --pin, or by the
# system's roots without one, and only after the CA is checked. It is never
# printed, nor passed to another program's arguments. Run again, it writes
# the same files and restarts the agent; an agent already joined keeps its
# certificate. QD_JOIN_NO_START=1 stops after step 4 and skips the checks
# of systemd and Docker (for verification), and QD_JOIN_ROOT=DIR writes
# every path under DIR.
set -eu

# The SHA-256 of the node agent this installation serves (step 3).
QD_NODE_SHA256=@QD_NODE_SHA256@

say() { printf 'qd-join: %s\n' "$*"; }
die() {
  printf 'qd-join: %s\n' "$*" >&2
  exit 1
}
usage() {
  printf '%s\n' "usage: sh qd-join.sh --url URL --internal-url URL --role ROLE --ca-sha256 HEX --token TOKEN [--name NAME] [--pin sha256//PIN]" >&2
  exit 2
}

URL='' INTERNAL_URL='' ROLE='' NAME='' CA_SHA256='' TOKEN='' PIN=''
while [ $# -gt 0 ]; do
  case $1 in
  --url | --internal-url | --role | --name | --ca-sha256 | --token | --pin)
    [ $# -ge 2 ] || usage
    case $1 in
    --url) URL=$2 ;;
    --internal-url) INTERNAL_URL=$2 ;;
    --role) ROLE=$2 ;;
    --name) NAME=$2 ;;
    --ca-sha256) CA_SHA256=$2 ;;
    --token) TOKEN=$2 ;;
    --pin) PIN=$2 ;;
    esac
    shift 2
    ;;
  *) usage ;;
  esac
done

[ -n "$URL" ] && [ -n "$INTERNAL_URL" ] && [ -n "$ROLE" ] && [ -n "$CA_SHA256" ] && [ -n "$TOKEN" ] || usage
label='^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'
printf '%s' "$ROLE" | grep -Eq "$label" || die "a bad role: $ROLE"
case $ROLE in app | updater) die "the role $ROLE is the master's own: it does not join" ;; esac
for u in "$URL" "$INTERNAL_URL"; do
  case $u in
  https://*) printf '%s' "$u" | grep -Eq '^https://[A-Za-z0-9._~:/-]+$' || die "a URL has characters it cannot have: $u" ;;
  *) die "every URL must be https://…: the token never travels unencrypted" ;;
  esac
done
URL=${URL%/}
INTERNAL_URL=${INTERNAL_URL%/}
INTERNAL_HOST=${INTERNAL_URL#https://}
INTERNAL_HOST=${INTERNAL_HOST%%/*}
INTERNAL_HOST=${INTERNAL_HOST%%:*}
if [ -z "$NAME" ]; then
  NAME=$(uname -n | cut -d. -f1 | tr '[:upper:]' '[:lower:]')
fi
printf '%s' "$NAME" | grep -Eq "$label" ||
  die "the machine's name '$NAME' is not lowercase letters, digits and hyphens (1 to 63): give one with --name"
CA_SHA256=$(printf '%s' "$CA_SHA256" | tr -d ':' | tr '[:upper:]' '[:lower:]')
printf '%s' "$CA_SHA256" | grep -Eq '^[0-9a-f]{64}$' || die "--ca-sha256 is not a SHA-256"
printf '%s' "$QD_NODE_SHA256" | grep -Eq '^[0-9a-f]{64}$' ||
  die "this installation serves no node agent (its API has no qd-node): nothing was done"
ROOT=${QD_JOIN_ROOT:-}
BIN=$ROOT/usr/local/bin
DIR=$ROOT/var/lib/qd-node
ETC=$ROOT/etc/qd-node
UNIT=$ROOT/etc/systemd/system/qd-node.service
JOURNALD=$ROOT/etc/systemd/journald.conf.d/qd.conf

# 1. Prerequisites.
[ -n "$ROOT" ] || [ "$(id -u)" = 0 ] || die "run it as root: it installs the node agent as a service"
for tool in curl sha256sum base64 sed getent; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool is missing"
done
if [ "${QD_JOIN_NO_START:-}" != 1 ]; then
  command -v systemctl >/dev/null 2>&1 || die "systemd is missing: the node agent runs as its service"
  docker compose version >/dev/null 2>&1 ||
    die "Docker and its compose plugin are needed: the role's services run on this server's Docker; nothing was done"
fi
getent hosts "$INTERNAL_HOST" >/dev/null 2>&1 ||
  die "the master's internal name $INTERNAL_HOST does not resolve here: add it (its address) to /etc/hosts or the DNS; nothing was done"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM
chmod 700 "$TMP"
# The TLS of every request: the pinned key with -k; or the system's roots,
# with the installation's CA beside them once it is checked (a web
# certificate that CA signs, where there is no public one). The CA itself is
# fetched without checking the server: its SHA-256 is checked instead, and
# nothing is sent before.
ROOTS=''
fetch() {
  if [ -n "$PIN" ]; then
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 -k --pinnedpubkey "$PIN" "$@"
  elif [ -n "$ROOTS" ]; then
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 --cacert "$ROOTS" "$@"
  else
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 "$@"
  fi
}

# 2. The CA, checked before the token goes anywhere.
code=$(if [ -n "$PIN" ]; then fetch -o "$TMP/ca.crt" -w '%{http_code}' "$URL/api/install/ca.crt"
  else curl -sS --proto '=https' --tlsv1.2 --max-time 300 -k -o "$TMP/ca.crt" -w '%{http_code}' "$URL/api/install/ca.crt"; fi) ||
  die "the installation could not be reached at $URL"
[ "$code" = 200 ] || die "the installation gave no CA ($code)"
got=$(sed -n '/-----BEGIN CERTIFICATE-----/,/-----END CERTIFICATE-----/p' "$TMP/ca.crt" |
  sed '/-----/d' | tr -d '\r\n' | base64 -d 2>/dev/null | sha256sum | cut -d' ' -f1)
[ "$got" = "$CA_SHA256" ] || die "the CA is not the one of --ca-sha256: stopped, the token was not sent"
say "the installation's CA checked"
# The system's roots and that CA, for what is fetched next.
for f in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/cert.pem; do
  [ -f "$f" ] && { cat "$f" >"$TMP/roots.pem"; break; }
done
cat "$TMP/ca.crt" >>"$TMP/roots.pem"
ROOTS=$TMP/roots.pem

# 3. The node agent, checked.
code=$(fetch -o "$TMP/qd-node" -w '%{http_code}' "$URL/api/install/qd-node") ||
  die "the installation could not be reached at $URL"
[ "$code" = 200 ] || die "the installation gave no node agent ($code); nothing was changed"
[ "$(sha256sum "$TMP/qd-node" | cut -d' ' -f1)" = "$QD_NODE_SHA256" ] ||
  die "the node agent is not this version's: stopped, nothing was changed"
say "the node agent checked"

# 4. The files, each written aside and renamed.
mkdir -p "$BIN" "$ETC" "$(dirname "$UNIT")"
mkdir -p "$DIR"
chmod 0700 "$DIR" "$ETC"
# put SRC DEST MODE
put() {
  cp "$1" "$2.new"
  chmod "$3" "$2.new"
  mv -f "$2.new" "$2"
}
put "$TMP/qd-node" "$BIN/qd-node" 0755
put "$TMP/ca.crt" "$DIR/ca.crt" 0644
if [ ! -f "$DIR/machine.pem" ]; then
  (umask 077 && printf '%s' "$TOKEN" >"$TMP/token")
  put "$TMP/token" "$ETC/token" 0600
fi
cat >"$TMP/qd-node.env" <<EOF
QD_AGENT_DIR=/var/lib/qd-node
QD_PUBLIC_URL=$URL/api
QD_INTERNAL_URL=$INTERNAL_URL
QD_MACHINE_NAME=$NAME
QD_JOIN_TOKEN_FILE=/etc/qd-node/token
QD_CA_SHA256=$CA_SHA256
QD_CA_FILE=/var/lib/qd-node/ca.crt
QD_REGISTRY_PULL=on
QD_METRICS_ADDR=127.0.0.1:9465
OBS_VM=$NAME
EOF
put "$TMP/qd-node.env" "$ETC/qd-node.env" 0600
cat >"$TMP/qd-node.service" <<'EOF'
[Unit]
Description=Quality Data node agent: this machine's certificate and its role's services
Wants=network-online.target docker.service
After=network-online.target docker.service

[Service]
EnvironmentFile=/etc/qd-node/qd-node.env
ExecStart=/usr/local/bin/qd-node
Restart=on-failure
RestartSec=30

[Install]
WantedBy=multi-user.target
EOF
put "$TMP/qd-node.service" "$UNIT" 0644
# The journal's cap; written (and journald restarted) only when it differs.
cat >"$TMP/journald.conf" <<'EOF'
# Quality Data (sdk decision 0027): the journal is only a buffer until the
# observability module's Alloy ships its lines to the lake's Loki.
[Journal]
SystemMaxUse=200M
EOF
JOURNALD_CHANGED=''
if [ ! -f "$JOURNALD" ] || [ "$(cat "$JOURNALD")" != "$(cat "$TMP/journald.conf")" ]; then
  mkdir -p "$(dirname "$JOURNALD")"
  put "$TMP/journald.conf" "$JOURNALD" 0644
  JOURNALD_CHANGED=1
fi
say "the node agent is installed as $NAME, role $ROLE"

# 5. Started.
if [ "${QD_JOIN_NO_START:-}" = 1 ]; then
  say "not started (QD_JOIN_NO_START=1)"
  exit 0
fi
if [ -n "$JOURNALD_CHANGED" ]; then
  systemctl restart systemd-journald.service
  say "the journal is capped at 200 MB ($JOURNALD)"
fi
systemctl daemon-reload
systemctl enable qd-node.service >/dev/null
systemctl restart qd-node.service
say "started: approve $NAME in Settings → Machines; its role's services start once it is approved"
