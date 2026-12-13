#!/bin/bash
# Whether a single RustFS node's volume, dumped with `docker compose cp`
# and restored, gives the lake back (decision 0091, V2; quality-sdk
# decision 0020, step 0), in two layouts: one drive (/data) and four drives
# (/data/1 to /data/4, each a volume of its own). For each:
#
#   1. seed: synthetic objects (three multipart), a bucket with object lock
#      (COMPLIANCE, one day), a lake user and its policy, an Iceberg table
#      with three snapshots through RustFS's REST catalog;
#   2. a dump taken while RustFS runs and objects and snapshots are being
#      written (`cp rustfs:/data -`), to record what it is worth;
#   3. RustFS stopped, dumped, the archive read to its end-of-archive
#      marker; then started, changed (objects deleted and added, a
#      snapshot, the user removed) and stopped;
#   4. the restore the node agent does: the volume emptied by the helper
#      image with the container's mounts (`find /data -mindepth 1
#      -delete`), the archive copied in (`cp - rustfs:/`), RustFS started:
#      every object version (key, version id, SHA-256), the object lock and
#      the locked version's retention, the user and its policy (and its keys
#      allowed and refused as before), the table and every snapshot's rows
#      must be those of the dump;
#   5. the running dump restored the same way: what comes back is printed
#      as [INFO] (not a check).
#
# Throwaway Compose projects (qd-verify-dump-…), no port published, random
# root keys never printed, synthetic data only. Run alone (no build at the
# same time), from the repository root:
#
#   bash tools/verify/lake_dump_restore.sh
#
# Needs docker with the compose plugin, uv (boto3, requests, pyiceberg) and
# openssl.
set -u
export LC_ALL=C
IMAGE=${RUSTFS_IMAGE:-docker.io/rustfs/rustfs:1.0.7@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c}
HELPER=${QD_HELPER:-busybox@sha256:a7dbc319b1438115a207e11930dc4bb3e643dcb3ec0bdd694bb36cd8fad289ec}
P=qd-verify-dump
D=$(mktemp -d)
chmod 700 "$D"
CASES=()
cleanup() {
  local c
  for c in "${CASES[@]}"; do compose "$c" down -v --timeout 2 >/dev/null 2>&1; done
  docker ps -aq --filter "name=^$P-" | xargs -r docker rm -f -v >/dev/null 2>&1
  [ -n "${CHURN_PID:-}" ] && kill "$CHURN_PID" 2>/dev/null
  rm -rf "$D"
}
trap cleanup EXIT
FAILED=0
ok() { printf '[OK  ] %s\n' "$*"; }
ko() {
  printf '[FAIL] %s\n' "$*"
  FAILED=1
}
note() { printf '[INFO] %s\n' "$*"; }

printf 'RUSTFS_ACCESS_KEY=qd%s\nRUSTFS_SECRET_KEY=%s\n' "$(openssl rand -hex 8)" "$(openssl rand -hex 20)" >"$D/root.env"
chmod 600 "$D/root.env"
docker image inspect "$HELPER" >/dev/null 2>&1 || docker pull -q "$HELPER" >/dev/null || exit 1

compose() { # CASE ARGS...
  local c=$1
  shift
  docker compose --project-name "$P-$c" --project-directory "$D/$c" --file "$D/$c/compose.yml" "$@"
}
lake() { # CASE MODE ARGS...: the Python side against the case's RustFS
  local c=$1 ip
  shift
  ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$(compose "$c" ps -q rustfs)")
  D=$D LAKE_IP=$ip uv run -q --no-project --with boto3==1.44.2 --with requests==2.34.2 \
    --with 'pyiceberg[pyarrow]==0.12.0' python3 -I tools/verify/lake_dump_restore.py "$@"
}
ends_whole() { # FILE: whole 512-byte blocks, the last two all zero
  local size
  size=$(stat -c %s "$1")
  [ "$size" -ge 1024 ] && [ $((size % 512)) = 0 ] && [ -z "$(tail -c 1024 "$1" | tr -d '\0' | head -c 1)" ]
}
restore() { # CASE ARCHIVE: the node agent's restore into the stopped container
  local c=$1 cid
  cid=$(compose "$c" ps -aq rustfs)
  docker run --rm --name "$P-empty" --network none --user 0:0 --volumes-from "$cid" \
    --entrypoint find "$HELPER" /data -mindepth 1 -delete 2>/dev/null
  compose "$c" cp - rustfs:/ <"$2"
}
layout() { # CASE VOLUMES MOUNTS...
  local c=$1 v=$2 m
  shift 2
  mkdir -p "$D/$c"
  {
    printf 'services:\n  rustfs:\n    image: %s\n    command: ["server", "--address", ":9000"]\n' "$IMAGE"
    printf '    env_file: [%s/root.env]\n    stop_grace_period: 30s\n' "$D"
    printf '    environment:\n      RUSTFS_VOLUMES: "%s"\n' "$v"
    [ $# -gt 1 ] && printf '      RUSTFS_UNSAFE_BYPASS_DISK_CHECK: "true"\n'
    printf '    volumes:\n'
    for m in "$@"; do printf '      - %s:%s\n' "$m" "$( [ "$m" = data ] && echo /data || echo "/data/${m#d}")"; done
    printf 'volumes:\n'
    for m in "$@"; do printf '  %s: {}\n' "$m"; done
  } >"$D/$c/compose.yml"
  CASES+=("$c")
}

run_case() { # CASE
  local c=$1
  echo "== $c: seed"
  # New volumes are root's, but for the image's own /data: RustFS's uid.
  compose "$c" run --rm --no-deps --user 0:0 --entrypoint chown rustfs -R 10001:10001 /data >/dev/null 2>&1
  compose "$c" up -d >/dev/null 2>&1 || { ko "$c: RustFS starts"; return; }
  lake "$c" wait || { ko "$c: RustFS answers"; compose "$c" logs --tail 5; return; }
  lake "$c" seed || ko "$c: seeded"
  lake "$c" state "$D/$c/seeded.json"

  echo "== $c: a dump while RustFS runs and is written to"
  rm -f "$D/stop"
  lake "$c" churn &
  CHURN_PID=$!
  sleep 5
  compose "$c" cp rustfs:/data - >"$D/$c/running.tar" 2>"$D/$c/cp.log"
  note "$c: running dump: status $?, $(stat -c %s "$D/$c/running.tar") bytes"
  touch "$D/stop"
  wait "$CHURN_PID"
  CHURN_PID=

  echo "== $c: a dump of the stopped RustFS"
  lake "$c" state "$D/$c/stopped.json"
  compose "$c" stop >/dev/null 2>&1
  local t0=$SECONDS
  if compose "$c" cp rustfs:/data - >"$D/$c/stopped.tar" 2>"$D/$c/cp2.log" && ends_whole "$D/$c/stopped.tar"; then
    ok "$c: stopped dump, $(stat -c %s "$D/$c/stopped.tar") bytes in $((SECONDS - t0))s, ends with the marker"
  else
    ko "$c: stopped dump: $(tail -1 "$D/$c/cp2.log")"
  fi
  note "$c: entries: $(tar -tf "$D/$c/stopped.tar" | cut -d/ -f1-3 | sort -u | head -8 | tr '\n' ' ')"
  compose "$c" start >/dev/null 2>&1
  lake "$c" wait >/dev/null && lake "$c" mutate || ko "$c: changed after the dump"
  compose "$c" stop >/dev/null 2>&1

  echo "== $c: the stopped dump restored"
  if restore "$c" "$D/$c/stopped.tar"; then
    compose "$c" start >/dev/null 2>&1
    lake "$c" wait && lake "$c" compare "$D/$c/stopped.json" || ko "$c: the lake as it was at the dump"
  else
    ko "$c: restore of the stopped dump"
  fi
  compose "$c" stop >/dev/null 2>&1

  echo "== $c: the running dump restored (findings, not checks)"
  if restore "$c" "$D/$c/running.tar"; then
    compose "$c" start >/dev/null 2>&1
    if lake "$c" wait >/dev/null; then
      lake "$c" compare "$D/$c/seeded.json" info
    else
      note "$c: RustFS does not answer after the running dump: $(compose "$c" logs --tail 3 2>&1 | tr '\n' ' ' | cut -c1-400)"
    fi
    note "$c: RustFS errors in its log: $(compose "$c" logs 2>&1 | grep -ciE 'error|corrupt|quorum')"
  else
    note "$c: the running dump does not restore"
  fi
  compose "$c" down -v --timeout 2 >/dev/null 2>&1
}

layout one /data data
layout four "/data/{1...4}" data d1 d2 d3 d4
run_case one
run_case four

echo
echo "date: $(date -u +%Y-%m-%d); $(docker version --format 'docker {{.Server.Version}}'); $(docker compose version)"
echo "image: $IMAGE"
if [ "$FAILED" = 0 ]; then echo "ALL OK"; else echo "SOME CHECKS FAILED"; fi
exit "$FAILED"
