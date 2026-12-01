# /// script
# requires-python = ">=3.11"
# dependencies = ["requests"]
# ///
"""A demo run through the API, for load tests on a dev installation: the
source's tables listed again, then _Run now_ on each dataset (extract and
evaluate), polled to the end, with each step's time. As a service
account's token (QD_API_TOKEN_FILE, read and never printed). Prints names,
states, counts and durations only, never a value.

    QD_API_TOKEN_FILE=~/.config/qd-dev/api-token \\
      uv run tools/dev/demo_run.py --source sqlserver_dev clientes_naturales clientes_juridicas
"""
import argparse
import os
import sys
import time
from pathlib import Path

import requests
import urllib3

urllib3.disable_warnings()
API = os.environ.get("QD_API", "https://localhost/api")


def client() -> requests.Session:
    s = requests.Session()
    s.verify = False
    token = Path(os.environ["QD_API_TOKEN_FILE"]).expanduser().read_text().strip()
    s.headers["authorization"] = f"Bearer {token}"
    return s


def wait(what: str, poll, done, timeout: float) -> tuple[dict, float]:
    started = time.monotonic()
    while True:
        state = poll()
        if done(state):
            return state, time.monotonic() - started
        if time.monotonic() - started > timeout:
            sys.exit(f"{what}: still {state.get('state')} after {timeout:.0f} s")
        time.sleep(3)


def listing(s: requests.Session, source: str, timeout: float) -> None:
    r = s.post(f"{API}/quality/sources/{source}/tables")
    if r.status_code != 202:
        sys.exit(f"tables of {source}: HTTP {r.status_code} {r.text[:200]}")
    view, took = wait(f"tables of {source}",
                      lambda: s.get(f"{API}/quality/sources/{source}/tables").json(),
                      lambda v: v.get("state") in ("listed", "failed"), timeout)
    print(f"source {source}: {view.get('state')} in {took:.1f} s, {len(view['tables'])} tables"
          f"{' (reason ' + str(view.get('reason')) + ')' if view.get('reason') else ''}")
    for t in view["tables"]:
        print(f"  {t.get('schema')}.{t.get('name')}: {len(t.get('columns', []))} columns")


def run(s: requests.Session, dataset: str, timeout: float) -> None:
    started = time.monotonic()
    r = s.post(f"{API}/quality/datasets/{dataset}/cuts", json={"rerun": "replace"})
    if r.status_code not in (201, 409):
        sys.exit(f"{dataset}: HTTP {r.status_code} {r.text[:200]}")
    out = r.json()
    cut_id = out.get("cut_id")
    print(f"{dataset}: cut {out['cut']} {out['outcome']}")
    seen, marks = None, {}

    def poll() -> dict:
        nonlocal seen
        cuts = s.get(f"{API}/quality/datasets/{dataset}/cuts").json()
        cut = next((c for c in cuts if c["id"] == cut_id), cuts[0] if cuts else {})
        if cut.get("state") != seen:
            seen = cut.get("state")
            marks[seen] = time.monotonic() - started
        return cut

    cut, took = wait(dataset, poll, lambda c: c.get("state") in ("done", "failed"), timeout)
    steps = ", ".join(f"{k} at {v:.1f} s" for k, v in marks.items())
    print(f"  {cut.get('state')} in {took:.1f} s ({steps}); records {cut.get('records')}"
          f"{'; failed at ' + str(cut.get('failed_at')) + ': ' + str(cut.get('error')) if cut.get('state') == 'failed' else ''}")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("datasets", nargs="*")
    p.add_argument("--source", help="list this source's tables first")
    p.add_argument("--times", type=int, default=1, help="run each dataset this many times")
    p.add_argument("--timeout", type=float, default=1800)
    a = p.parse_args()
    s = client()
    if a.source:
        listing(s, a.source, a.timeout)
    for i in range(a.times):
        for d in a.datasets:
            if a.times > 1:
                print(f"round {i + 1}/{a.times}")
            run(s, d, a.timeout)


if __name__ == "__main__":
    main()
