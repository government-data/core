#!/bin/sh
# Joins this server to a Quality Data installation with a machine role an
# installed module declares (decisions 0029 and 0066; quality-sdk decision
# 0013 and its ruling R3 of 2026-11-29). Settings → Machines shows the
# command that downloads it, checks its SHA-256 and runs it; run it as that
# command says, as root:
#
#   sh qd-join.sh --url 'https://<domain>' --internal-url 'https://<master>/api' \
#     --role ROLE --ca-sha256 '<the CA's SHA-256>' --token 'qdj_…' [--name NAME] \
#     [--pin 'sha256//<key pin>'] [--disks auto|none|DEVICE[,DEVICE…]]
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
#   3b. for a lake role (lake, lake-replica), prepares the machine's data
#      disks, the lake's drives (--disks, `auto` by default for those roles,
#      `none` for the others): each a whole disk with nothing on it (no
#      partition, file system, RAID or LVM signature, not mounted, not the
#      root's), or each one named; formatted XFS with the label
#      qd-drive-<n>, mounted at /var/lib/qd-lake/drives/<n> by its UUID
#      (/etc/fstab, nofail), owned by the lake's uid (10001). A disk that
#      holds anything is never formatted: named, it stops the script; found
#      by `auto`, it is left alone. Run again, the drives labelled
#      qd-drive-<n> are mounted again and nothing is formatted; a machine
#      that has its drives, or joined without any, takes no new disk (RustFS
#      refuses a drive more or less). The drives found go to qd-node.env
#      (QD_DRIVES, QD_DRIVES_DIR), which the node agent says at its join
#      and hands its role's modules;
#   4. writes /usr/local/bin/qd-node (0755), its directory /var/lib/qd-node
#      (0700, with the CA), /etc/qd-node/token (0600; the agent deletes it
#      once joined), /etc/qd-node/qd-node.env and the systemd unit
#      qd-node.service, each written aside and renamed; the agent serves
#      its metrics on 127.0.0.1:9465 alone (mutual TLS, decision 0102),
#      for the observability module's Alloy on this host; and a cap of
#      200 MB on the systemd journal (/etc/systemd/journald.conf.d/qd.conf,
#      sdk decision 0027): the node agent logs to journald, and the journal
#      is only a buffer until Alloy ships its lines to the lake's Loki;
#   4b. the machine's own security updates (sdk decision 0031), unless
#      QD_JOIN_SECURITY_UPDATES=off (a machine patched by the customer's
#      own tools): on Debian and Ubuntu, unattended-upgrades installed and
#      set in /etc/apt/apt.conf.d/52quality-data-security-updates to the
#      distribution's security origin only, daily, never rebooting by
#      itself and never upgrading Docker's packages (Docker's engine, CLI,
#      containerd, Compose; the distribution's docker.io, containerd, runc),
#      and needrestart told not to restart Docker, containerd or qd-node:
#      the files install.sh writes on the master. A package that cannot be
#      installed is warned about and the join goes on;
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
# every path under DIR. QD_JOIN_DISKS_ONLY=1 runs step 3b alone, after the
# arguments are read (for verification; QD_JOIN_DISK_TYPES, `disk` by
# default, lets `auto` take loop devices too, and QD_JOIN_DISK_CANDIDATES
# limits it to the devices it lists).
set -eu

# The SHA-256 of the node agent this installation serves (step 3).
QD_NODE_SHA256=@QD_NODE_SHA256@

say() { printf 'qd-join: %s\n' "$*"; }
die() {
  printf 'qd-join: %s\n' "$*" >&2
  exit 1
}
usage() {
  printf '%s\n' "usage: sh qd-join.sh --url URL --internal-url URL --role ROLE --ca-sha256 HEX --token TOKEN [--name NAME] [--pin sha256//PIN] [--disks auto|none|DEVICE[,DEVICE…]]" >&2
  exit 2
}

URL='' INTERNAL_URL='' ROLE='' NAME='' CA_SHA256='' TOKEN='' PIN='' DISKS=''
while [ $# -gt 0 ]; do
  case $1 in
  --url | --internal-url | --role | --name | --ca-sha256 | --token | --pin | --disks)
    [ $# -ge 2 ] || usage
    case $1 in
    --url) URL=$2 ;;
    --internal-url) INTERNAL_URL=$2 ;;
    --role) ROLE=$2 ;;
    --name) NAME=$2 ;;
    --ca-sha256) CA_SHA256=$2 ;;
    --token) TOKEN=$2 ;;
    --pin) PIN=$2 ;;
    --disks) DISKS=$2 ;;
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

# 3b. The lake's drives: the data disks a lake role keeps RustFS's data on.
DRIVES_DIR=/var/lib/qd-lake/drives
FSTAB=$ROOT/etc/fstab
# RustFS's user in the lake module (its manifest's secrets.uid).
LAKE_UID=10001
DRIVES_FOUND=0
if [ -z "$DISKS" ]; then
  case $ROLE in lake | lake-replica) DISKS=auto ;; *) DISKS=none ;; esac
fi

# The drives labelled qd-drive-<n> here, one "<n> <device> <uuid>" a line,
# by n.
our_drives() {
  blkid -c /dev/null -t TYPE=xfs -o device 2>/dev/null | while read -r dev; do
    label=$(blkid -c /dev/null -s LABEL -o value "$dev" 2>/dev/null) || continue
    case $label in qd-drive-[1-9] | qd-drive-[1-9][0-9]) ;; *) continue ;; esac
    printf '%s %s %s\n' "${label#qd-drive-}" "$(readlink -f "$dev")" \
      "$(blkid -c /dev/null -s UUID -o value "$dev")"
  done | sort -n
}

# Whether $1 holds nothing: a block device with no file system, partition
# table, RAID or LVM signature, nothing below it, not mounted, not swap.
blank() {
  [ -b "$1" ] || return 1
  rc=0
  blkid -p "$1" >/dev/null 2>&1 || rc=$?
  [ "$rc" = 2 ] || return 1
  [ "$(lsblk -rno NAME "$1" 2>/dev/null | wc -l)" = 1 ] || return 1
  [ -z "$(lsblk -rno MOUNTPOINT "$1" 2>/dev/null | tr -d ' \n')" ] || return 1
  real=$(readlink -f "$1")
  [ -z "$(ls -A "/sys/class/block/${real##*/}/holders" 2>/dev/null)" ] || return 1
  ! grep -q "^$real " /proc/swaps 2>/dev/null
}

# Every whole disk with nothing on it, by name: what `auto` takes.
blank_disks() {
  types=${QD_JOIN_DISK_TYPES:-disk}
  only=${QD_JOIN_DISK_CANDIDATES:-}
  lsblk -dbprno NAME,TYPE,RO,SIZE 2>/dev/null | while read -r dev type ro size; do
    case ",$types," in *",$type,"*) ;; *) continue ;; esac
    if [ -n "$only" ]; then
      case " $only " in *" $dev "*) ;; *) continue ;; esac
    fi
    case $dev in /dev/zram*) continue ;; esac
    [ "$ro" = 0 ] && [ "${size:-0}" -ge 1073741824 ] && blank "$dev" && printf '%s\n' "$dev"
  done
  return 0
}

put() {
  cp "$1" "$2.new"
  chmod "$3" "$2.new"
  mv -f "$2.new" "$2"
}

prepare_drives() {
  [ "$DISKS" = none ] && return 0
  case $ROLE in
  lake | lake-replica) ;;
  *) die "--disks is for a lake role (lake, lake-replica): $ROLE keeps no drives; nothing was done" ;;
  esac
  for tool in lsblk blkid findmnt mount readlink sort awk cmp; do
    command -v "$tool" >/dev/null 2>&1 ||
      die "$tool is missing: it prepares the lake's data disks (--disks none keeps the lake's data on the root disk); nothing was done"
  done
  ours=$(our_drives)
  have=$(printf '%s\n' "$ours" | grep -c . || true)
  n=1
  for d in $(printf '%s\n' "$ours" | cut -d' ' -f1); do
    [ "$d" = "$n" ] || die "the drives labelled qd-drive-<n> here are not 1 to $have, one each: $(printf '%s' "$ours" | cut -d' ' -f1 | tr '\n' ' '); nothing was done"
    n=$((n + 1))
  done
  if [ "$have" -gt 0 ]; then
    if [ "$DISKS" != auto ]; then
      for dev in $(printf '%s' "$DISKS" | tr ',' ' '); do
        printf '%s\n' "$ours" | cut -d' ' -f2 | grep -qx "$(readlink -f "$dev")" ||
          die "this machine has its $have drive(s) already, and $dev is not one: RustFS takes no drive more or less; nothing was formatted"
      done
    fi
    left=$(blank_disks | grep -c . || true)
    [ "$left" = 0 ] || say "$left blank disk(s) left alone: this machine's $have drive(s) are set"
  elif [ -f "$DIR/machine.pem" ]; then
    say "this machine joined without data drives: its lake keeps its data where it is, and no disk is formatted"
    return 0
  else
    if [ "$DISKS" = auto ]; then
      new=$(blank_disks)
    else
      new=$(printf '%s' "$DISKS" | tr ',' '\n' | grep . || true)
      for dev in $new; do
        blank "$dev" || die "$dev is not a disk with nothing on it (a file system, a partition, a RAID or LVM signature, mounted or in use): it is never formatted; nothing was done"
      done
      [ -z "$(for dev in $new; do readlink -f "$dev"; done | sort | uniq -d)" ] ||
        die "--disks names a disk twice; nothing was done"
    fi
    count=$(printf '%s\n' "$new" | grep -c . || true)
    if [ "$count" = 0 ]; then
      say "no blank data disk: the lake keeps its data on the root disk (one drive, which never grows)"
      return 0
    fi
    [ "$count" -le 32 ] || die "$count disks: a lake node has 32 drives at most; nothing was done"
    command -v mkfs.xfs >/dev/null 2>&1 || die "mkfs.xfs is missing: install xfsprogs; nothing was formatted"
    n=1
    for dev in $new; do
      # No -f: mkfs.xfs itself refuses a device that holds anything.
      mkfs.xfs -q -L "qd-drive-$n" "$dev" || die "$dev could not be formatted (drive $n)"
      say "drive $n: $dev formatted XFS (qd-drive-$n)"
      n=$((n + 1))
    done
    ours=$(our_drives)
    have=$(printf '%s\n' "$ours" | grep -c . || true)
    [ "$have" = "$count" ] || die "$count disk(s) formatted but $have found labelled qd-drive-<n>"
  fi
  # Each mounted at DRIVES_DIR/<n>, in fstab by its UUID (nofail: a disk
  # gone leaves its folder empty on the root disk, which the lake's RustFS
  # refuses as a drive rather than filling the root disk).
  mkdir -p "$ROOT$DRIVES_DIR"
  chmod 0755 "$ROOT$DRIVES_DIR"
  mkdir -p "$(dirname "$FSTAB")"
  [ -f "$FSTAB" ] || : >"$FSTAB"
  awk -v dir="$DRIVES_DIR/" 'index($2, dir) != 1' "$FSTAB" >"$DTMP/fstab"
  printf '%s\n' "$ours" | while read -r d dev uuid; do
    printf 'UUID=%s %s/%s xfs defaults,noatime,nofail 0 0\n' "$uuid" "$DRIVES_DIR" "$d"
  done >>"$DTMP/fstab"
  if ! cmp -s "$DTMP/fstab" "$FSTAB"; then
    put "$DTMP/fstab" "$FSTAB" 0644
    say "the drives are in $FSTAB, by UUID"
  fi
  printf '%s\n' "$ours" | while read -r d dev uuid; do
    mp=$ROOT$DRIVES_DIR/$d
    mkdir -p "$mp"
    on=$(findmnt -rno SOURCE --mountpoint "$mp" 2>/dev/null || true)
    if [ -z "$on" ]; then
      mount -t xfs -o noatime "$dev" "$mp" || die "drive $d ($dev) could not be mounted at $mp"
    elif [ "$(readlink -f "$on")" != "$dev" ]; then
      die "$mp has $on mounted, not drive $d ($dev)"
    fi
    chown "$LAKE_UID:$LAKE_UID" "$mp"
    chmod 0700 "$mp"
  done
  DRIVES_FOUND=$have
  say "the lake's drives: $have, mounted under $DRIVES_DIR"
}

if [ "${QD_JOIN_DISKS_ONLY:-}" = 1 ]; then
  DTMP=$(mktemp -d)
  trap 'rm -rf "$DTMP"' EXIT INT TERM
  prepare_drives
  say "drives: $DRIVES_FOUND"
  exit 0
fi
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

# 3b. The lake's drives (a lake role's data disks), before any file is
# written: a refusal here leaves the machine as it was.
DTMP=$TMP
prepare_drives

# 4. The files, each written aside and renamed.
mkdir -p "$BIN" "$ETC" "$(dirname "$UNIT")"
mkdir -p "$DIR"
chmod 0700 "$DIR" "$ETC"
# put SRC DEST MODE: defined above.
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
if [ "$DRIVES_FOUND" -gt 0 ]; then
  printf 'QD_DRIVES=%s\nQD_DRIVES_DIR=%s\n' "$DRIVES_FOUND" "$DRIVES_DIR" >>"$TMP/qd-node.env"
fi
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

# 4b. The machine's own security updates (the master's install.sh writes the
# same files: sdk packaging/host-updates.sh).
security_updates() {
  if [ "${QD_JOIN_SECURITY_UPDATES:-on}" = off ]; then
    say "QD_JOIN_SECURITY_UPDATES=off: this machine's security updates are its operator's"
    return 0
  fi
  if ! command -v apt-get >/dev/null 2>&1 || ! command -v dpkg >/dev/null 2>&1; then
    say "not a Debian or Ubuntu machine: keep its security updates yourself"
    return 0
  fi
  if [ -z "$ROOT" ] && ! dpkg-query -W -f='${Status}' unattended-upgrades 2>/dev/null | grep -q 'ok installed'; then
    if ! DEBIAN_FRONTEND=noninteractive apt-get install -y -qq unattended-upgrades >/dev/null 2>&1 &&
      ! { DEBIAN_FRONTEND=noninteractive apt-get update -qq >/dev/null 2>&1 &&
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq unattended-upgrades >/dev/null 2>&1; }; then
      say "warning: could not install unattended-upgrades: this machine's security updates are not automatic"
      return 0
    fi
  fi
  cat >"$TMP/52quality-data-security-updates" <<'EOF'
// Quality Data (sdk decision 0031): security updates only, applied every
// day; no automatic reboot (qd doctor says when one is needed); Docker never
// moves under the agent's services.
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
APT::Periodic::AutocleanInterval "7";
#clear Unattended-Upgrade::Allowed-Origins;
#clear Unattended-Upgrade::Origins-Pattern;
Unattended-Upgrade::Origins-Pattern {
        "origin=Debian,codename=${distro_codename}-security,label=Debian-Security";
        "origin=Ubuntu,archive=${distro_codename}-security";
        "origin=UbuntuESM,archive=${distro_codename}-infra-security";
        "origin=UbuntuESMApps,archive=${distro_codename}-apps-security";
};
Unattended-Upgrade::Package-Blacklist {
        "docker-ce";
        "docker-ce-cli";
        "docker-ce-rootless-extras";
        "docker-buildx-plugin";
        "docker-compose-plugin";
        "containerd.io";
        "docker.io";
        "docker-compose-v2";
        "containerd";
        "runc";
};
Unattended-Upgrade::Automatic-Reboot "false";
Unattended-Upgrade::Remove-Unused-Dependencies "false";
EOF
  mkdir -p "$ROOT/etc/apt/apt.conf.d"
  put "$TMP/52quality-data-security-updates" "$ROOT/etc/apt/apt.conf.d/52quality-data-security-updates" 0644
  if [ -d "$ROOT/etc/needrestart" ]; then
    cat >"$TMP/90-quality-data.conf" <<'EOF'
# Quality Data (sdk decision 0031): an upgraded library never restarts
# Docker, containerd or the agents by itself (their services would stop).
$nrconf{override_rc}{qr(^docker)} = 0;
$nrconf{override_rc}{qr(^containerd)} = 0;
$nrconf{override_rc}{qr(^quality-data-agent)} = 0;
$nrconf{override_rc}{qr(^qd-node)} = 0;
EOF
    mkdir -p "$ROOT/etc/needrestart/conf.d"
    put "$TMP/90-quality-data.conf" "$ROOT/etc/needrestart/conf.d/90-quality-data.conf" 0644
  fi
  if [ -z "$ROOT" ] && [ "${QD_JOIN_NO_START:-}" != 1 ]; then
    systemctl enable --now apt-daily.timer apt-daily-upgrade.timer >/dev/null 2>&1 ||
      say "warning: could not start apt's daily timers: security updates are not automatic"
  fi
  say "security updates are automatic (security origin only, no automatic reboot, Docker's packages left out)"
}
security_updates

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
