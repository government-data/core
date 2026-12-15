#!/bin/sh
# Joins this server to a Government Data installation with a machine role an
# installed module declares (decisions 0029 and 0066; quality-sdk decision
# 0013 and its ruling R3 of 2026-11-29). Settings → Machines shows the
# command that downloads it, checks its SHA-256 and runs it; run it as that
# command says, as root:
#
#   sh qd-join.sh --url 'https://<domain>' --internal-url 'https://<master>/api' \
#     --role ROLE --ca-sha256 '<the CA's SHA-256>' --token 'qdj_…' [--name NAME] \
#     [--master-address IP] [--pin 'sha256//<key pin>'] [--disks auto|none|DEVICE[,DEVICE…]]
#
# What it does, in this order, and nothing before its checks pass:
#   1. checks what it needs: root, curl, sha256sum, base64, systemd, Docker
#      and its compose plugin (the role's services run on this host's
#      Docker), and that the master's internal name resolves here: with
#      --master-address (the master's QD_CORE_ADDRESS, which the command
#      Settings shows carries), a name of the master that does not resolve
#      (its internal name, and lakegate. and trino. of it; the public
#      address's host) is reached at that address meanwhile and written to
#      /etc/hosts in step 4, on one line marked `# qd-node repoint` (which
#      `qd-node repoint` moves with the master): no DNS entry needed;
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
#      refuses a drive more or less). A machine that has no drives and
#      finds no blank data disk (or is given --disks none) is refused
#      before anything is written, with the disks it sees: a pool machine
#      needs one blank data disk, the system disk is never the lake's
#      drive. The drives found go to qd-node.env
#      (QD_DRIVES, QD_DRIVES_DIR), which the node agent says at its join
#      and hands its role's modules;
#   3c. for a lake role, unless --disks none: the machine's ONE data disk
#      under DRBD 9 (core decision 0109): downloads the lake's DRBD tool
#      (qd-lake-drbd) and the lake kit (LINBIT's drbd-dkms, drbd-utils and
#      drbd-reactor), each checked against the SHA-256 this script names
#      (QD_LAKE_TOOL_SHA256, QD_LAKE_KIT_SHA256 of the kit's SHA256SUMS),
#      installs DRBD 9 (dkms, the running kernel's headers, their meta
#      package and arping from this machine's own apt sources) and names
#      the one blank data disk (--disks auto: the only blank whole disk,
#      none or several is a refusal; or --disks DEVICE). Nothing is written
#      on the disk here: once the machine is approved, qd-node makes DRBD's
#      metadata on it and, on the lake's first machine, its file system.
#      The disk goes to qd-node.env (QD_LAKE_DRBD, QD_LAKE_DRBD_DISK) with
#      QD_DRIVES=1 under /var/lib/qd-lake/drives, where the DRBD file
#      system is mounted while this machine holds the lake. The older
#      drives (each blank disk XFS, 3b; pools, no replica possible) only
#      when asked, with QD_JOIN_LAKE_DRIVES=xfs, or on a machine that has
#      them already. Several blank disks with --disks auto and neither is
#      a refusal before anything is written: the script says how to
#      choose (--disks DEVICE for the one DRBD disk, or
#      QD_JOIN_LAKE_DRIVES=xfs for the older drives); so is --disks naming
#      several disks without QD_JOIN_LAKE_DRIVES=xfs;
#   4. writes the master's names that did not resolve into /etc/hosts
#      (step 1), /usr/local/bin/qd-node (0755), its directory /var/lib/qd-node
#      (0700, with the CA), /etc/qd-node/token (0600; the agent deletes it
#      once joined), /etc/qd-node/qd-node.env and the systemd unit
#      qd-node.service, each written aside and renamed; the agent serves
#      its metrics on 127.0.0.1:9465 alone (mutual TLS, decision 0102),
#      for the observability module's Alloy on this host; and a cap of
#      200 MB on the systemd journal (/etc/systemd/journald.conf.d/qd.conf,
#      sdk decision 0027): the node agent logs to journald, and the journal
#      is only a buffer until Alloy ships its lines to the lake's Loki;
#      the machine's own OS updates are not the platform's (sdk decision
#      0031 as amended on 2026-12-10): its IT keeps them with its own
#      process; this script changes nothing in apt (QD_JOIN_SECURITY_UPDATES,
#      from before, is ignored with a notice);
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
# The SHA-256 of the lake's DRBD tool, and of the lake kit's SHA256SUMS
# (step 3c; core decision 0109).
QD_LAKE_TOOL_SHA256=@QD_LAKE_TOOL_SHA256@
QD_LAKE_KIT_SHA256=@QD_LAKE_KIT_SHA256@

say() { printf 'qd-join: %s\n' "$*"; }
die() {
  printf 'qd-join: %s\n' "$*" >&2
  exit 1
}
usage() {
  printf '%s\n' "usage: sh qd-join.sh --url URL --internal-url URL --role ROLE --ca-sha256 HEX --token TOKEN [--name NAME] [--master-address IP] [--pin sha256//PIN] [--disks auto|none|DEVICE[,DEVICE…]]" >&2
  exit 2
}

URL='' INTERNAL_URL='' ROLE='' NAME='' CA_SHA256='' TOKEN='' PIN='' DISKS='' MASTER_ADDRESS=''
while [ $# -gt 0 ]; do
  case $1 in
  --url | --internal-url | --role | --name | --ca-sha256 | --token | --pin | --disks | --master-address)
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
    --master-address) MASTER_ADDRESS=$2 ;;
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
URL_HOST=${URL#https://}
URL_HOST=${URL_HOST%%/*}
URL_PORT=443
case $URL_HOST in *:*) URL_PORT=${URL_HOST##*:} URL_HOST=${URL_HOST%:*} ;; esac
# The master's address, an IPv4 or IPv6 address (curl's --resolve wants
# the latter in brackets).
MASTER_AT=''
if [ -n "$MASTER_ADDRESS" ]; then
  if printf '%s' "$MASTER_ADDRESS" | grep -Eq '^([0-9]{1,3}\.){3}[0-9]{1,3}$'; then
    MASTER_AT=$MASTER_ADDRESS
  elif printf '%s' "$MASTER_ADDRESS" | grep -Eq '^[0-9A-Fa-f]*:[0-9A-Fa-f:]+$'; then
    MASTER_AT="[$MASTER_ADDRESS]"
  else
    die "--master-address $MASTER_ADDRESS is not an IP address"
  fi
fi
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

# A pool machine (QD_JOIN_LAKE_DRIVES=xfs) with no blank data disk: refused
# before anything is written. The system disk is never the lake's drive.
no_data_disk() {
  {
    printf 'qd-join: no blank data disk found: a pool machine needs exactly one blank data disk for the lake (the system disk is never used). The disks seen here:\n'
    lsblk -o NAME,SIZE,TYPE,FSTYPE,PTTYPE,MOUNTPOINT 2>&1 | sed 's/^/  /'
    printf 'qd-join: add a blank data disk and run again, or name it with --disks DEV. A disk that holds anything is never taken: clear it with wipefs -a DEV only if you are sure nothing on it is needed. Nothing was done\n'
  } >&2
  exit 1
}

prepare_drives() {
  if [ "$DISKS" = none ]; then
    case $ROLE in lake | lake-replica) [ "${QD_JOIN_LAKE_DRIVES:-}" != xfs ] || no_data_disk ;; esac
    return 0
  fi
  # A lake role's one disk is DRBD's (step 3c), unless the older drives of
  # several disks are asked for (pools of decision 0108).
  case $ROLE in lake | lake-replica) [ "${QD_JOIN_LAKE_DRIVES:-}" = xfs ] || return 0 ;; esac
  case $ROLE in
  lake | lake-replica) ;;
  *) die "--disks is for a lake role (lake, lake-replica): $ROLE keeps no drives; nothing was done" ;;
  esac
  for tool in lsblk blkid findmnt mount readlink sort awk cmp; do
    command -v "$tool" >/dev/null 2>&1 ||
      die "$tool is missing: it prepares the lake's data disks; nothing was done"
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
    [ "$count" != 0 ] || no_data_disk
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

# Which way a lake role keeps its data (core decision 0109): its ONE data
# disk under DRBD (3c), the default; the older drives (3b, each blank disk
# XFS, pools of decision 0108) only when asked (QD_JOIN_LAKE_DRIVES=xfs) or
# when this machine has them already. Several blank disks with `auto`, or
# several named, and nothing asked: refused, nothing written, with how to
# choose (a lake machine has one data disk; the older layout is never
# taken by surprise).
choose_lake_layout() {
  case $ROLE in lake | lake-replica) ;; *) return 0 ;; esac
  [ "$DISKS" != none ] && [ -z "${QD_JOIN_LAKE_DRIVES:-}" ] || return 0
  if [ -n "$(our_drives)" ]; then
    QD_JOIN_LAKE_DRIVES=xfs
    say "this machine has the older lake drives (qd-drive-<n>): kept, without DRBD"
    return 0
  fi
  if grep -q '^QD_LAKE_DRBD_DISK=' "$ETC/qd-node.env" 2>/dev/null; then return 0; fi
  case $DISKS in
  auto)
    found=$(blank_disks | tr '\n' ' ' | sed 's/ *$//')
    [ "$(printf '%s' "$found" | wc -w)" -ge 2 ] || return 0
    die "several blank disks here ($found): a lake machine keeps ONE data disk, under DRBD (core decision 0109). Name it and run again with --disks DEVICE (e.g. --disks ${found%% *}); the others are left alone. Only for the older layout of drives and pools, with no replica possible, run it with QD_JOIN_LAKE_DRIVES=xfs in the environment: every blank disk becomes a drive. Nothing was done"
    ;;
  *,*)
    die "--disks names several disks ($DISKS): a lake machine keeps ONE data disk, under DRBD (core decision 0109); name one. Only for the older layout of drives and pools, with no replica possible, run it with QD_JOIN_LAKE_DRIVES=xfs in the environment. Nothing was done"
    ;;
  esac
}

if [ "${QD_JOIN_DISKS_ONLY:-}" = 1 ]; then
  DTMP=$(mktemp -d)
  trap 'rm -rf "$DTMP"' EXIT INT TERM
  choose_lake_layout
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
# The master's names this machine does not resolve (with --master-address:
# reached at it now, written to /etc/hosts in step 4).
UNRESOLVED=''
if ! getent hosts "$INTERNAL_HOST" >/dev/null 2>&1; then
  [ -n "$MASTER_ADDRESS" ] ||
    die "the master's internal name $INTERNAL_HOST does not resolve here: add it (its address) to /etc/hosts or the DNS, or run the join command Settings → Machines shows now (it carries the master's address); nothing was done"
  UNRESOLVED="$INTERNAL_HOST lakegate.$INTERNAL_HOST trino.$INTERNAL_HOST"
fi
RESOLVE=''
if [ "$URL_HOST" != "$INTERNAL_HOST" ] && ! getent hosts "$URL_HOST" >/dev/null 2>&1; then
  [ -n "$MASTER_ADDRESS" ] ||
    die "the installation's address $URL_HOST does not resolve here: add it (the master's address) to /etc/hosts or the DNS; nothing was done"
  UNRESOLVED="${UNRESOLVED:+$UNRESOLVED }$URL_HOST"
  RESOLVE="$URL_HOST:$URL_PORT:$MASTER_AT"
elif [ "$URL_HOST" = "$INTERNAL_HOST" ] && [ -n "$UNRESOLVED" ]; then
  RESOLVE="$URL_HOST:$URL_PORT:$MASTER_AT"
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM
chmod 700 "$TMP"
# The TLS of every request: the pinned key with -k; or the system's roots,
# with the installation's CA beside them once it is checked (a web
# certificate that CA signs, where there is no public one). The CA itself is
# fetched without checking the server: its SHA-256 is checked instead, and
# nothing is sent before.
ROOTS=''
# shellcheck disable=SC2086 # RESOLVE: none, or one word with no space
fetch() {
  if [ -n "$PIN" ]; then
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 ${RESOLVE:+--resolve $RESOLVE} -k --pinnedpubkey "$PIN" "$@"
  elif [ -n "$ROOTS" ]; then
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 ${RESOLVE:+--resolve $RESOLVE} --cacert "$ROOTS" "$@"
  else
    curl -sS --proto '=https' --tlsv1.2 --max-time 300 ${RESOLVE:+--resolve $RESOLVE} "$@"
  fi
}

# 2. The CA, checked before the token goes anywhere.
code=$(if [ -n "$PIN" ]; then fetch -o "$TMP/ca.crt" -w '%{http_code}' "$URL/api/install/ca.crt"
  else curl -sS --proto '=https' --tlsv1.2 --max-time 300 ${RESOLVE:+--resolve $RESOLVE} -k -o "$TMP/ca.crt" -w '%{http_code}' "$URL/api/install/ca.crt"; fi) ||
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

# Which way a lake role keeps its data, before anything is written
# (choose_lake_layout above).
choose_lake_layout

# 3b. The lake's drives (a lake role's data disks), before any file is
# written: a refusal here leaves the machine as it was.
DTMP=$TMP
prepare_drives

# 3c. A lake role's one data disk under DRBD (core decision 0109): the
# lake's DRBD tool and kit from the installation, each checked against the
# SHA-256 this script names; DRBD 9 installed (dkms, the kernel's headers
# and arping from this machine's own apt sources); the one blank data disk
# named (--disks auto: the only one; or the one named). Nothing is written
# on it here: qd-node prepares it once the machine is approved. Run again,
# the disk named before is kept.
LAKE_DISK=''
LAKE_DRBD_DIR=/var/lib/qd-lake/drives
prepare_lake_drbd() {
  case $ROLE in lake | lake-replica) ;; *) return 0 ;; esac
  [ "$DISKS" = none ] && return 0
  [ "${QD_JOIN_LAKE_DRIVES:-}" = xfs ] && return 0
  command -v bash >/dev/null 2>&1 || die "bash is missing: the lake's DRBD tool needs it; nothing was done"
  printf '%s' "$QD_LAKE_TOOL_SHA256" | grep -Eq '^[0-9a-f]{64}$' ||
    die "this installation serves no lake DRBD tool: nothing was done"
  code=$(fetch -o "$TMP/qd-lake-drbd" -w '%{http_code}' "$URL/api/install/lake-drbd") ||
    die "the installation could not be reached at $URL"
  [ "$code" = 200 ] || die "the installation gave no lake DRBD tool ($code); nothing was changed"
  [ "$(sha256sum "$TMP/qd-lake-drbd" | cut -d' ' -f1)" = "$QD_LAKE_TOOL_SHA256" ] ||
    die "the lake DRBD tool is not this version's: stopped, nothing was changed"
  mkdir -p "$TMP/kit"
  if printf '%s' "$QD_LAKE_KIT_SHA256" | grep -Eq '^[0-9a-f]{64}$'; then
    code=$(fetch -o "$TMP/kit/SHA256SUMS" -w '%{http_code}' "$URL/api/install/lake-kit/SHA256SUMS") ||
      die "the installation could not be reached at $URL"
    [ "$code" = 200 ] || die "the installation gave no lake kit ($code); nothing was changed"
    [ "$(sha256sum "$TMP/kit/SHA256SUMS" | cut -d' ' -f1)" = "$QD_LAKE_KIT_SHA256" ] ||
      die "the lake kit is not this version's: stopped, nothing was changed"
    for f in $(awk '{ print $2 }' "$TMP/kit/SHA256SUMS"); do
      printf '%s' "$f" | grep -Eq '^[A-Za-z0-9._~+-]+$' || die "the lake kit names a bad file: $f"
      code=$(fetch -o "$TMP/kit/$f" -w '%{http_code}' "$URL/api/install/lake-kit/$f") ||
        die "the installation could not be reached at $URL"
      [ "$code" = 200 ] || die "the installation gave no $f of the lake kit ($code)"
    done
  else
    say "this installation serves no lake kit: DRBD 9 must be on this machine already"
  fi
  bash "$TMP/qd-lake-drbd" install "$TMP/kit" ||
    die "DRBD 9 could not be installed: the lake's disk needs it (--disks none keeps the lake's data on the root disk, with no replica possible)"
  was=$(sed -n 's/^QD_LAKE_DRBD_DISK=//p' "$ETC/qd-node.env" 2>/dev/null || true)
  if [ -n "$was" ] && [ -b "$was" ]; then
    LAKE_DISK=$was
    say "the lake's disk stays $LAKE_DISK"
  else
    LAKE_DISK=$(bash "$TMP/qd-lake-drbd" claim "${DISKS:-auto}") || die "no data disk for the lake; nothing was done"
    say "the lake's disk: $LAKE_DISK (DRBD's, prepared once this machine is approved)"
  fi
}
prepare_lake_drbd

# 4. The files, each written aside and renamed. First the master's names
# that did not resolve (step 1), at its address, on a line `qd-node
# repoint` moves with the master: qd-node reaches it by them.
if [ -n "$UNRESOLVED" ]; then
  HOSTS=$ROOT/etc/hosts
  mkdir -p "$(dirname "$HOSTS")"
  [ -f "$HOSTS" ] || : >"$HOSTS"
  chmod 0644 "$HOSTS"
  printf '%s %s # qd-node repoint\n' "$MASTER_ADDRESS" "$UNRESOLVED" >>"$HOSTS"
  say "the master's names did not resolve here: $UNRESOLVED → $MASTER_ADDRESS in /etc/hosts"
fi
mkdir -p "$BIN" "$ETC" "$(dirname "$UNIT")"
mkdir -p "$DIR"
chmod 0700 "$DIR" "$ETC"
# put SRC DEST MODE: defined above.
put "$TMP/qd-node" "$BIN/qd-node" 0755
if [ -n "$LAKE_DISK" ]; then
  mkdir -p "$ROOT/usr/local/sbin" "$ROOT$LAKE_DRBD_DIR/1"
  put "$TMP/qd-lake-drbd" "$ROOT/usr/local/sbin/qd-lake-drbd" 0755
fi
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
if [ -n "$LAKE_DISK" ]; then
  printf 'QD_LAKE_DRBD=1\nQD_LAKE_DRBD_DISK=%s\nQD_DRIVES=1\nQD_DRIVES_DIR=%s\n' "$LAKE_DISK" "$LAKE_DRBD_DIR" >>"$TMP/qd-node.env"
fi
put "$TMP/qd-node.env" "$ETC/qd-node.env" 0600
cat >"$TMP/qd-node.service" <<'EOF'
[Unit]
Description=Government Data node agent: this machine's certificate and its role's services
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
# Government Data (sdk decision 0027): the journal is only a buffer until the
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

# The machine's OS updates are its IT's (sdk decision 0031 as amended):
# nothing set here. A variable from older join commands is only noted.
if [ -n "${QD_JOIN_SECURITY_UPDATES:-}" ]; then
  say "QD_JOIN_SECURITY_UPDATES is no longer used and is ignored: this machine's OS updates are its IT's"
fi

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
