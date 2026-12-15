#!/bin/bash
# join.sh's step 3b, the lake's drives (finding 8 of the load test of
# 2026-12-09), on loop devices in a throwaway privileged container (alpine
# with util-linux and xfsprogs), every path under QD_JOIN_ROOT, nothing
# else of join.sh run (QD_JOIN_DISKS_ONLY=1), the older drives of several
# disks (QD_JOIN_LAKE_DRIVES=xfs; a lake on DRBD has one, core decision 0109):
#
#   (1) four blank disks named: formatted XFS qd-drive-1..4, in fstab by
#       UUID (nofail), mounted under /var/lib/qd-lake/drives/<n>, owned by
#       10001, 0700;
#   (2) run again: nothing formatted (same UUIDs), the same fstab;
#   (3) a disk with a file system named: refused, its file system intact;
#   (4) `auto` over five candidates, one holding ext4: the four blank ones,
#       the fifth left alone;
#   (5) a blank disk more, `auto` again: left alone, still four drives;
#   (6) a machine that joined without drives: nothing formatted;
#   (7) --disks for a role that is not a lake's: refused;
#   (8) without QD_JOIN_LAKE_DRIVES (the DRBD default), `auto` over several
#       blank disks: refused, saying how to choose (--disks DEVICE or
#       QD_JOIN_LAKE_DRIVES=xfs), nothing formatted; several disks named:
#       refused the same; one blank disk: no drive formatted (it is DRBD's,
#       step 3c); a machine with the older drives: kept without being asked;
#   (9) QD_JOIN_LAKE_DRIVES=xfs (a pool machine) with no blank data disk
#       (`auto` over a disk holding ext4 only), or with --disks none:
#       refused, non-zero, the disks seen listed, --disks DEV and wipefs
#       said, nothing formatted, no fstab written (the system disk is never
#       the lake's drive).
#
# Only the loop devices this script attaches are ever named or taken
# (QD_JOIN_DISK_CANDIDATES); they are detached in a trap. Run from the
# repository root, as a user that may run privileged containers:
#
#   bash tools/verify/join_lake_disks.sh
set -u
IMAGE=${QD_VERIFY_IMAGE:-alpine:3}
root="$(cd "$(dirname "$0")/../.." && pwd)"
W=$(mktemp -d)
chmod 755 "$W"
sed 's/@QD_NODE_SHA256@/'"$(printf '0%.0s' $(seq 64))"'/' "$root/infra/join/join.sh" >"$W/join.sh"
cat >"$W/run.sh" <<'IN'
set -u
apk add -q util-linux xfsprogs e2fsprogs >/dev/null 2>&1 || { echo "FAIL apk add"; exit 1; }
failed=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; failed=1; }
L=''
for i in 1 2 3 4 5 6; do
  truncate -s 1100M "/w/d$i"
  L="$L $(losetup -f --show "/w/d$i")"
done
set -- $L
A=$1 B=$2 C=$3 D=$4 E=$5 F=$6
cleanup() {
  for m in /r/var/lib/qd-lake/drives/*; do umount "$m" 2>/dev/null; done
  for l in $L; do losetup -d "$l" 2>/dev/null; done
}
trap cleanup EXIT
mkfs.ext4 -q "$E"
J() { # role disks…
  QD_JOIN_DISKS_ONLY=1 QD_JOIN_LAKE_DRIVES=xfs QD_JOIN_ROOT=/r QD_JOIN_DISK_TYPES=loop QD_JOIN_DISK_CANDIDATES="$CAND" \
    sh /w/join.sh --url https://qd.example --internal-url https://qd-master/api --role "$1" \
    --ca-sha256 "$(printf 'a%.0s' $(seq 64))" --token qdj_x --name lake-1 ${2:+--disks "$2"} 2>&1
}
JD() { # role disks…, without QD_JOIN_LAKE_DRIVES (the DRBD default)
  QD_JOIN_DISKS_ONLY=1 QD_JOIN_ROOT=/r QD_JOIN_DISK_TYPES=loop QD_JOIN_DISK_CANDIDATES="$CAND" \
    sh /w/join.sh --url https://qd.example --internal-url https://qd-master/api --role "$1" \
    --ca-sha256 "$(printf 'a%.0s' $(seq 64))" --token qdj_x --name lake-1 ${2:+--disks "$2"} 2>&1
}
uuids() { for d in "$@"; do blkid -c /dev/null -s UUID -o value "$d"; done | tr '\n' ' '; }
reset() {
  for m in /r/var/lib/qd-lake/drives/*; do umount "$m" 2>/dev/null; done
  rm -rf /r
  for d in "$A" "$B" "$C" "$D" "$F"; do wipefs -qa "$d"; done
}
CAND=''
out=$(J lake "$A,$B,$C,$D")
echo "$out" | sed 's/^/  /'
labels=$(for d in $A $B $C $D; do blkid -c /dev/null -s LABEL -o value "$d"; done | tr '\n' ' ')
[ "$labels" = "qd-drive-1 qd-drive-2 qd-drive-3 qd-drive-4 " ] && ok "(1) four drives labelled 1 to 4" || bad "(1) labels: $labels"
[ "$(grep -c '^UUID=.* /var/lib/qd-lake/drives/[1-4] xfs defaults,noatime,nofail 0 0$' /r/etc/fstab)" = 4 ] &&
  ok "(1) fstab by UUID, nofail" || { bad "(1) fstab"; cat /r/etc/fstab; }
m=0
for n in 1 2 3 4; do
  findmnt -rn --mountpoint "/r/var/lib/qd-lake/drives/$n" >/dev/null &&
    [ "$(stat -c '%u %a' "/r/var/lib/qd-lake/drives/$n")" = "10001 700" ] && m=$((m + 1))
done
[ "$m" = 4 ] && ok "(1) mounted, 10001, 0700" || bad "(1) mounted and owned: $m of 4"
echo "$out" | grep -q "drives: 4$" && ok "(1) says 4 drives" || bad "(1) count"
before=$(uuids $A $B $C $D)
cp /r/etc/fstab /w/fstab.1
out=$(J lake "$A,$B,$C,$D")
[ "$(uuids $A $B $C $D)" = "$before" ] && cmp -s /r/etc/fstab /w/fstab.1 && echo "$out" | grep -q "drives: 4$" &&
  ok "(2) run again: nothing formatted, same fstab" || { bad "(2) again"; echo "$out"; }
out=$(J lake "")
echo "$out" | grep -q "drives: 4$" && ok "(2) auto on a machine with its drives: 4" || { bad "(2) auto again"; echo "$out"; }

reset
out=$(J lake "$A,$E")
[ "$(blkid -c /dev/null -s TYPE -o value "$E")" = ext4 ] && [ -z "$(blkid -c /dev/null -s TYPE -o value "$A")" ] &&
  echo "$out" | grep -q "is never formatted" && ok "(3) a disk holding a file system: refused, nothing formatted" ||
  { bad "(3) refusal"; echo "$out"; }

reset
CAND="$A $B $C $D $E"
out=$(J lake "")
echo "$out" | sed 's/^/  /'
[ "$(blkid -c /dev/null -s TYPE -o value "$E")" = ext4 ] && echo "$out" | grep -q "drives: 4$" &&
  ok "(4) auto: the four blank disks, the ext4 one left alone" || bad "(4) auto"
CAND="$A $B $C $D $E $F"
out=$(J lake "")
echo "$out" | grep -q "1 blank disk(s) left alone" && echo "$out" | grep -q "drives: 4$" &&
  [ -z "$(blkid -c /dev/null -s TYPE -o value "$F")" ] && ok "(5) a blank disk more: left alone" || { bad "(5)"; echo "$out"; }

reset
mkdir -p /r/var/lib/qd-node && echo x >/r/var/lib/qd-node/machine.pem
out=$(J lake "")
[ -z "$(blkid -c /dev/null -s TYPE -o value "$A")" ] && echo "$out" | grep -q "joined without data drives" &&
  ok "(6) joined without drives: nothing formatted" || { bad "(6)"; echo "$out"; }
rm -rf /r
out=$(J trino-worker "$A")
echo "$out" | grep -q "is for a lake role" && [ -z "$(blkid -c /dev/null -s TYPE -o value "$A")" ] &&
  ok "(7) --disks for another role: refused" || { bad "(7)"; echo "$out"; }

reset
CAND="$A $B $C"
out=$(JD lake "")
rc=$?
echo "$out" | sed 's/^/  /'
[ "$rc" != 0 ] && echo "$out" | grep -q "several blank disks here" && echo "$out" | grep -q -- "--disks DEVICE" &&
  echo "$out" | grep -q "QD_JOIN_LAKE_DRIVES=xfs" && [ -z "$(uuids $A $B $C | tr -d ' ')" ] &&
  ok "(8) several blank disks, nothing asked: refused, how to choose said, nothing formatted" || { bad "(8) auto"; echo "$out"; }
out=$(JD lake-replica "$A,$B")
rc=$?
[ "$rc" != 0 ] && echo "$out" | grep -q "names several disks" && [ -z "$(uuids $A $B | tr -d ' ')" ] &&
  ok "(8) several disks named without QD_JOIN_LAKE_DRIVES: refused" || { bad "(8) named"; echo "$out"; }
CAND="$A"
out=$(JD lake "")
echo "$out" | grep -q "drives: 0$" && [ -z "$(uuids $A | tr -d ' ')" ] &&
  ok "(8) one blank disk: no drive formatted (DRBD's)" || { bad "(8) one"; echo "$out"; }
CAND="$A $B"
J lake "$A,$B" >/dev/null
CAND="$A $B $C"
out=$(JD lake "")
echo "$out" | grep -q "older lake drives" && echo "$out" | grep -q "drives: 2$" &&
  ok "(8) the older drives kept without being asked" || { bad "(8) older kept"; echo "$out"; }

reset
CAND="$E"
out=$(J lake "")
rc=$?
echo "$out" | sed 's/^/  /'
[ "$rc" != 0 ] && echo "$out" | grep -q "no blank data disk found" && echo "$out" | grep -q "system disk is never used" &&
  echo "$out" | grep -q "NAME.*SIZE.*TYPE.*FSTYPE.*PTTYPE.*MOUNTPOINT" && echo "$out" | grep -q -- "--disks DEV" &&
  echo "$out" | grep -q "wipefs -a DEV" && ! echo "$out" | grep -q "drives:" &&
  [ "$(blkid -c /dev/null -s TYPE -o value "$E")" = ext4 ] && [ ! -e /r/etc/fstab ] && [ ! -e /r/var/lib/qd-lake ] &&
  ok "(9) pool machine, no blank data disk: refused, disks listed, nothing written" || { bad "(9) auto"; echo "$out"; }
CAND="$A"
out=$(J lake none)
rc=$?
[ "$rc" != 0 ] && echo "$out" | grep -q "no blank data disk found" && [ -z "$(uuids $A | tr -d ' ')" ] && [ ! -e /r/etc/fstab ] &&
  ok "(9) pool machine with --disks none: refused, nothing formatted" || { bad "(9) none"; echo "$out"; }
[ "$failed" = 0 ] && echo "PASS all" || echo FAIL
exit $failed
IN
docker run --rm --privileged -v "$W:/w" "$IMAGE" sh /w/run.sh
rc=$?
docker run --rm -v "$W:/w" "$IMAGE" sh -c 'rm -f /w/d*' >/dev/null 2>&1
rm -rf "$W"
exit $rc
