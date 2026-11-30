"""The lake's side of tools/verify/lake_dump_restore.sh (decision 0091, V2).

Talks to one throwaway RustFS at http://$LAKE_IP:9000 with the root keys of
$D/root.env (never printed). Modes:

  wait              until a signed ListBuckets answers 200
  seed              synthetic objects (some multipart), a bucket with object
                    lock, a lake user and its policy, an Iceberg table with
                    three snapshots through RustFS's REST catalog
  churn             writes objects and table snapshots until $D/stop exists
  state FILE        writes what the lake holds to FILE (JSON)
  mutate            changes it: objects deleted and added, a snapshot, the
                    user removed
  compare FILE [info]
                    the lake against FILE; `info` prints what differs as
                    [INFO] and never fails

Prints [OK  ], [FAIL] and [INFO]; exits 1 if a check fails.
"""

import hashlib
import io
import json
import os
import sys
import time

import boto3
import pyarrow as pa
import requests
from botocore.auth import S3SigV4Auth
from botocore.awsrequest import AWSRequest
from botocore.config import Config
from botocore.credentials import Credentials
from boto3.s3.transfer import TransferConfig
from pyiceberg.catalog.rest import RestCatalog

D = os.environ["D"]
LAKE = f"http://{os.environ['LAKE_IP']}:9000"
DATA, LOCK, WH, CHURN = "verify-data", "verify-lock", "verify-warehouse", "verify-churn"
USER = "verify-user"
FAILED = []


def env_keys(name, a, s):
    d = dict(line.strip().split("=", 1) for line in open(f"{D}/{name}") if "=" in line)
    return d[a], d[s]


ROOT = env_keys("root.env", "RUSTFS_ACCESS_KEY", "RUSTFS_SECRET_KEY")


def client(keys):
    return boto3.client("s3", endpoint_url=LAKE, aws_access_key_id=keys[0], aws_secret_access_key=keys[1],
                        region_name="us-east-1",
                        config=Config(s3={"addressing_style": "path"}, retries={"max_attempts": 2}))


s3 = client(ROOT)


def signed(method, path, body=b"", keys=ROOT):
    data = body if isinstance(body, bytes) else json.dumps(body).encode()
    h = {"x-amz-content-sha256": hashlib.sha256(data).hexdigest()}
    aws = AWSRequest(method=method, url=LAKE + path, data=data, headers=h)
    S3SigV4Auth(Credentials(*keys), "s3", "us-east-1").add_auth(aws)
    return requests.request(method, LAKE + path, data=data, headers=dict(aws.headers), timeout=30)


class SigV4Adapter(requests.adapters.HTTPAdapter):
    """RustFS wants x-amz-content-sha256 on every signed catalog request."""

    def add_headers(self, request, **kwargs):
        body = request.body or b""
        body = body.encode() if isinstance(body, str) else body
        request.headers["x-amz-content-sha256"] = hashlib.sha256(body).hexdigest()
        request.headers.pop("connection", None)
        aws = AWSRequest(method=request.method, url=request.url, data=body, headers=dict(request.headers))
        S3SigV4Auth(Credentials(*ROOT), "s3", "us-east-1").add_auth(aws)
        request.headers.update(dict(aws.headers))


class RustFSCatalog(RestCatalog):
    def _init_sigv4(self, session):
        session.mount(self.uri, SigV4Adapter())


def catalog():
    return RustFSCatalog("rustfs", **{
        "uri": f"{LAKE}/iceberg", "warehouse": WH, "rest.sigv4-enabled": "true",
        "rest.signing-region": "us-east-1", "rest.signing-name": "s3",
        "py-io-impl": "pyiceberg.io.pyarrow.PyArrowFileIO", "s3.endpoint": LAKE,
        "s3.access-key-id": ROOT[0], "s3.secret-access-key": ROOT[1], "s3.region": "us-east-1",
        "s3.force-virtual-addressing": "false"})


def rows(start, n):
    return pa.table({"id": pa.array(range(start, start + n), pa.int64()),
                     "v": pa.array([f"synthetic-{i}" for i in range(start, start + n)])})


MULTI = TransferConfig(multipart_threshold=5 * 1024 * 1024, multipart_chunksize=5 * 1024 * 1024)


def put(bucket, key, size, seed):
    body = hashlib.sha256(seed.encode()).digest() * (size // 32 + 1)
    s3.upload_fileobj(io.BytesIO(body[:size]), bucket, key, Config=MULTI)


def wait():
    for _ in range(60):
        try:
            if signed("GET", "/").status_code == 200:
                print("[OK  ] the lake answers")
                return
        except requests.RequestException:
            pass
        time.sleep(2)
    sys.exit("[FAIL] the lake does not answer")


def seed():
    s3.create_bucket(Bucket=DATA)
    for i in range(120):
        put(DATA, f"part/o{i:03}", 2048 + i * 613, f"o{i}")
    for i in range(3):
        put(DATA, f"big/m{i}", 12 * 1024 * 1024 + i, f"m{i}")
    s3.create_bucket(Bucket=LOCK, ObjectLockEnabledForBucket=True)
    s3.put_object_lock_configuration(Bucket=LOCK, ObjectLockConfiguration={
        "ObjectLockEnabled": "Enabled", "Rule": {"DefaultRetention": {"Mode": "COMPLIANCE", "Days": 1}}})
    s3.put_object(Bucket=LOCK, Key="cut.parquet", Body=b"synthetic locked cut")
    policy = {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Action": ["s3:*"],
              "Resource": [f"arn:aws:s3:::{DATA}", f"arn:aws:s3:::{DATA}/*"]}]}
    secret = hashlib.sha256(os.urandom(32)).hexdigest()
    with open(f"{D}/user.env", "w") as f:
        os.chmod(f"{D}/user.env", 0o600)
        f.write(f"ACCESS={USER}\nSECRET={secret}\n")
    for method, path, body in [
            ("PUT", f"/rustfs/admin/v3/add-canned-policy?name={USER}", policy),
            ("PUT", f"/rustfs/admin/v3/add-user?accessKey={USER}", {"secretKey": secret, "status": "enabled"}),
            ("PUT", f"/rustfs/admin/v3/set-user-or-group-policy?policyName={USER}&userOrGroup={USER}"
                    "&isGroup=false", b"")]:
        r = signed(method, path, body)
        expect(f"admin {path.split('?')[0].rsplit('/', 1)[1]}", 200, r.status_code)
    s3.create_bucket(Bucket=WH)
    expect("the warehouse's table bucket", 200, signed("PUT", f"/iceberg/v1/buckets/{WH}").status_code)
    cat = catalog()
    cat.create_namespace("verify")
    t = cat.create_table(("verify", "t"), schema=rows(0, 1).schema)
    for k in range(3):
        t.append(rows(k * 100, 100))
    expect("snapshots of the seeded table", 3, len(cat.load_table(("verify", "t")).snapshots()))


def churn():
    s3.create_bucket(Bucket=CHURN)
    t, i = catalog().load_table(("verify", "t")), 0
    while not os.path.exists(f"{D}/stop"):
        put(CHURN, f"c{i:04}", 6 * 1024 * 1024 + i, f"c{i}")
        if i % 3 == 0:
            t.append(rows(10000 + i * 10, 10))
        i += 1
    print(f"[INFO] churn: {i} objects written while the dump ran")


def versions(bucket):
    out, kw = [], {"Bucket": bucket}
    while True:
        page = s3.list_object_versions(**kw)
        for v in page.get("Versions", []):
            body = s3.get_object(Bucket=bucket, Key=v["Key"], VersionId=v["VersionId"])["Body"].read()
            out.append([v["Key"], v["VersionId"], hashlib.sha256(body).hexdigest()])
        if not page.get("IsTruncated"):
            return sorted(out)
        kw.update(KeyMarker=page["NextKeyMarker"], VersionIdMarker=page.get("NextVersionIdMarker", ""))


def safe(fn):
    try:
        return fn()
    except Exception as e:  # what fails is the finding, recorded as such
        return f"error: {type(e).__name__}: {str(e).splitlines()[0][:160]}"


def table_state():
    t = catalog().load_table(("verify", "t"))
    snaps = [s.snapshot_id for s in t.snapshots()]
    return {"snapshots": snaps, "rows": [t.scan(snapshot_id=s).to_arrow().num_rows for s in snaps]}


def state():
    buckets = sorted(b["Name"] for b in s3.list_buckets()["Buckets"])
    lock = safe(lambda: s3.get_object_lock_configuration(Bucket=LOCK)["ObjectLockConfiguration"])
    locked = safe(lambda: versions(LOCK)[0])
    ret = safe(lambda: s3.get_object_retention(Bucket=LOCK, Key="cut.parquet", VersionId=locked[1])["Retention"])
    user = signed("GET", f"/rustfs/admin/v3/user-info?accessKey={USER}")
    info = user.json() if user.status_code == 200 else f"{user.status_code}"
    return {"buckets": buckets, "objects": {b: safe(lambda b=b: versions(b)) for b in buckets},
            "lock": lock, "retention": json.loads(json.dumps(ret, default=str)),
            "user": {k: info.get(k) for k in ("status", "policyName")} if isinstance(info, dict) else info,
            "table": safe(table_state)}


def mutate():
    for i in range(0, 120, 7):
        s3.delete_object(Bucket=DATA, Key=f"part/o{i:03}")
    put(DATA, "after/dump", 4096, "after")
    catalog().load_table(("verify", "t")).append(rows(90000, 5))
    expect("the user removed", 200, signed("DELETE", f"/rustfs/admin/v3/remove-user?accessKey={USER}").status_code)


def live_checks(report):
    user = env_keys("user.env", "ACCESS", "SECRET")
    own = signed("GET", f"/{DATA}?list-type=2&max-keys=1", keys=user).status_code
    other = signed("GET", f"/{WH}?list-type=2&max-keys=1", keys=user).status_code
    report("the user's keys list its bucket", 200, own)
    report("the user's keys are refused another bucket", 403, other)
    locked = safe(lambda: versions(LOCK)[0][1])
    try:
        s3.delete_object(Bucket=LOCK, Key="cut.parquet", VersionId=locked)
        refused = "deleted"
    except Exception:
        refused = "refused"
    report("deleting the locked version", "refused", refused)


def compare(path, info):
    want = json.load(open(path))
    got = state()

    def report(name, w, g):
        if info:
            print(f"[INFO] {name}: {'as before' if w == g else f'expected {str(w)[:120]}, got {str(g)[:160]}'}")
        else:
            expect(name, w, g)

    for key in ("buckets", "lock", "retention", "user", "table"):
        report(key, want[key], got[key])
    for b, objs in want["objects"].items():
        g = got["objects"].get(b)
        if not isinstance(objs, list) or not isinstance(g, list):
            detail = g if isinstance(g, str) else "bucket missing"
        else:
            w, h = set(map(tuple, objs)), set(map(tuple, g))
            detail = f"{len(objs)} versions" if w == h else f"{len(w - h)} missing or changed, {len(h - w)} extra"
        report(f"objects of {b} (key, version, SHA-256)", f"{len(objs)} versions", detail)
    live_checks(report)


def expect(name, wanted, got):
    print(f"[OK  ] {name}: {got}" if wanted == got else f"[FAIL] {name}: expected {wanted!r}, got {got!r}")
    if wanted != got:
        FAILED.append(name)


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "state":
        json.dump(state(), open(sys.argv[2], "w"))
    elif mode == "compare":
        compare(sys.argv[2], len(sys.argv) > 3 and sys.argv[3] == "info")
    else:
        {"wait": wait, "seed": seed, "churn": churn, "mutate": mutate}[mode]()
    sys.exit(1 if FAILED else 0)
