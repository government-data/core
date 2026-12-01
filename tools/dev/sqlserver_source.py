# /// script
# requires-python = ">=3.11"
# dependencies = ["duckdb", "requests"]
# ///
"""The dev SQL Server source (decision 0048, Implementation step 6): the
stack of infra/sqlserver up, the database `qd_dev` with a read-only login,
each Parquet file of tmp/datos loaded into a table of `dbo` named after it,
and the source `sqlserver_dev` pointed at it, which Trino reads through its
connector (decision 0090).

Two setups:

- the core's dev stack: the passwords in the repository's .env, the API
  logged in as its bootstrap administrator, the source on 127.0.0.1;
- sdk's dev platform (`tools/dev/platform.sh`): `QD_SQLSERVER_NETWORK`
  names the Trino nodes' network (`engine-trino_engine`), where SQL Server
  joins as `sqlserver`; `QD_API_TOKEN_FILE` holds a service account's token
  (Settings, Users and access), read and never printed. `--trino-catalog
  CONTAINER` writes the source's catalog `src_<source>` into that
  coordinator's catalog store and restarts it: nothing in the core creates
  a source's catalog yet (decision 0090, point 9).

Environment: `QD_SQLSERVER_ENV` (the file of passwords, default .env),
`QD_SQLSERVER_DATA` (the Parquet files, default tmp/datos), `QD_API`
(default https://localhost/api).

tmp/datos holds a cooperative's data and stays on this machine: it is read
by DuckDB and SQL Server only; this prints names, types and counts, never a
value. The passwords are made the first time and kept in .env, never
printed. Loading again replaces the tables.

From the repository root, with the dev stack and the API up:

    uv run tools/dev/sqlserver_source.py
    QD_SQLSERVER_ENV=~/.config/qd-dev/sqlserver.env QD_SQLSERVER_NETWORK=engine-trino_engine \
      QD_API_TOKEN_FILE=~/.config/qd-dev/api-token \
      uv run tools/dev/sqlserver_source.py --trino-catalog engine-trino-coordinator-1
"""
import argparse
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import duckdb
import requests
import urllib3

urllib3.disable_warnings()
ROOT = Path(__file__).resolve().parents[2]
DATA = Path(os.environ.get("QD_SQLSERVER_DATA", ROOT / "tmp" / "datos")).expanduser()
ENV_FILE = Path(os.environ.get("QD_SQLSERVER_ENV", ROOT / ".env")).expanduser()
NETWORK = os.environ.get("QD_SQLSERVER_NETWORK", "")
TOKEN_FILE = os.environ.get("QD_API_TOKEN_FILE", "")
STACK = ["docker", "compose", "--project-directory", str(ROOT), "--env-file", str(ENV_FILE),
         "-p", "data-quality-sqlserver", "-f", str(ROOT / "infra/sqlserver/docker-compose.yml")]
CONTAINER, DATABASE, READER, SOURCE = (
    "data-quality-sqlserver-sqlserver-1", "qd_dev", "qd_reader", "sqlserver_dev")
# On a network, the Trino nodes reach it by its alias; else on this machine.
HOST = "sqlserver" if NETWORK else "127.0.0.1"
API = os.environ.get("QD_API", "https://localhost/api")


def env() -> dict[str, str]:
    lines = ENV_FILE.read_text().splitlines() if ENV_FILE.exists() else []
    return dict(l.split("=", 1) for l in lines if "=" in l and not l.startswith("#"))


def passwords() -> dict[str, str]:
    """SQLSERVER_SA_PASSWORD and SQLSERVER_READER_PASSWORD, made once."""
    values = env()
    missing = [k for k in ("SQLSERVER_SA_PASSWORD", "SQLSERVER_READER_PASSWORD") if not values.get(k)]
    if missing:
        with ENV_FILE.open("a") as f:
            f.write("\n# The dev SQL Server source (tools/dev/sqlserver_source.py)\n")
            for key in missing:
                values[key] = f"Qd-{secrets.token_hex(16)}!a1"
                f.write(f"{key}={values[key]}\n")
    return values


def sql(sa: str, query: str, database: str = "master") -> str:
    """Runs `query` as sa, the password in the environment, not the arguments."""
    out = subprocess.run(
        ["docker", "exec", "-e", "SQLCMDPASSWORD", CONTAINER, "/opt/mssql-tools18/bin/sqlcmd",
         "-C", "-b", "-S", "localhost", "-U", "sa", "-d", database, "-h", "-1", "-W", "-Q",
         f"SET NOCOUNT ON; {query}"],
        env={**os.environ, "SQLCMDPASSWORD": sa}, capture_output=True, text=True, check=False)
    if out.returncode != 0:
        # SQL Server's message names objects, never a row: safe to show.
        sys.exit(f"sqlserver: {out.stdout.strip()} {out.stderr.strip()}")
    return out.stdout.strip()


def bracket(name: str) -> str:
    return "[" + name.replace("]", "]]") + "]"


def mssql_type(duck: str) -> str:
    t = duck.upper()
    if t == "BOOLEAN":
        return "BIT"
    if t in ("TINYINT", "SMALLINT", "UTINYINT"):
        return "SMALLINT"
    if t in ("INTEGER", "USMALLINT"):
        return "INT"
    if t in ("BIGINT", "UINTEGER"):
        return "BIGINT"
    if t in ("HUGEINT", "UBIGINT"):
        return "DECIMAL(38,0)"
    if t == "FLOAT":
        return "REAL"
    if t == "DOUBLE":
        return "FLOAT"
    if t.startswith("DECIMAL"):
        return t
    if t == "DATE":
        return "DATE"
    if t.startswith("TIMESTAMP"):
        return "DATETIME2(6)"
    return "NVARCHAR(MAX)"


def as_csv(column: str, duck: str) -> str:
    """How DuckDB writes a column for SQL Server's BULK INSERT."""
    quoted = '"' + column.replace('"', '""') + '"'
    t = duck.upper()
    if t == "BOOLEAN":
        return f"CAST({quoted} AS INTEGER)"
    if t.startswith("TIMESTAMP"):
        return f"strftime(CAST({quoted} AS TIMESTAMP), '%Y-%m-%d %H:%M:%S.%f')"
    return quoted


def load(sa: str, parquet: Path, scratch: Path) -> None:
    table = parquet.stem
    db = duckdb.connect()
    columns = db.execute(f"DESCRIBE SELECT * FROM read_parquet('{parquet}')").fetchall()
    rows = db.execute(f"SELECT count(*) FROM read_parquet('{parquet}')").fetchone()[0]
    csv = scratch / f"{table}.csv"
    select = ", ".join(as_csv(name, duck) for name, duck, *_ in columns)
    db.execute(f"COPY (SELECT {select} FROM read_parquet('{parquet}')) TO '{csv}' "
               "(FORMAT csv, HEADER false, QUOTE '\"', ESCAPE '\"')")
    definition = ", ".join(f"{bracket(name)} {mssql_type(duck)} NULL" for name, duck, *_ in columns)
    sql(sa, f"DROP TABLE IF EXISTS dbo.{bracket(table)}; CREATE TABLE dbo.{bracket(table)} ({definition});",
        DATABASE)
    inside = f"/var/opt/mssql/load/{table}.csv"
    subprocess.run(["docker", "exec", "-u", "root", CONTAINER, "mkdir", "-p", "/var/opt/mssql/load"], check=True)
    # SQL Server on Linux reads no UTF-8 (no CODEPAGE): UTF-16, as `widechar`.
    wide = scratch / f"{table}.utf16.csv"
    with csv.open(encoding="utf-8", newline="") as src, wide.open("w", encoding="utf-16", newline="") as dst:
        shutil.copyfileobj(src, dst, 1 << 20)
    csv.unlink()
    subprocess.run(["docker", "cp", "-q", str(wide), f"{CONTAINER}:{inside}"], check=True)
    wide.unlink()
    subprocess.run(["docker", "exec", "-u", "root", CONTAINER, "chmod", "644", inside], check=True)
    try:
        sql(sa, f"BULK INSERT dbo.{bracket(table)} FROM '{inside}' WITH (FORMAT = 'CSV', "
                "FIELDQUOTE = '\"', DATAFILETYPE = 'widechar', ROWTERMINATOR = '\\n', TABLOCK);", DATABASE)
    finally:
        subprocess.run(["docker", "exec", "-u", "root", CONTAINER, "rm", "-f", inside], check=True)
    loaded = sql(sa, f"SELECT COUNT(*) FROM dbo.{bracket(table)};", DATABASE)
    kinds = sorted({mssql_type(duck) for _, duck, *_ in columns})
    print(f"  dbo.{table}: {len(columns)} columns ({', '.join(kinds)}), {rows} rows read, {loaded} loaded")
    if str(rows) != loaded:
        sys.exit(f"dbo.{table}: the counts differ")


def session() -> tuple[requests.Session, dict[str, str]]:
    """The API as a service account's token (QD_API_TOKEN_FILE), or logged
    in as the dev stack's bootstrap administrator."""
    s = requests.Session()
    s.verify = False
    if TOKEN_FILE:
        token = Path(TOKEN_FILE).expanduser().read_text().strip()
        return s, {"authorization": f"Bearer {token}"}
    values = env()
    s.post(f"{API}/auth/login", json={"email": values["ADMIN_BOOTSTRAP_EMAIL"],
                                       "password": values["ADMIN_BOOTSTRAP_PASSWORD"]})
    return s, {"x-csrf-token": requests.utils.unquote(s.cookies.get("csrf", ""))}


def register(reader: str) -> None:
    s, headers = session()
    body = {"driver": "sqlserver",
            "fields": {"host": HOST, "port": "1433", "database": DATABASE,
                       "options": "encrypt=false"},
            "secrets": {"user": READER, "password": reader}}
    r = s.put(f"{API}/quality/sources/{SOURCE}", json=body, headers=headers)
    print(f"source {SOURCE}: HTTP {r.status_code} (201 created, 204 saved again)")
    if r.status_code not in (201, 204):
        sys.exit(r.text[:200])


def join_network() -> None:
    """SQL Server on the Trino nodes' network as `sqlserver`, once."""
    joined = subprocess.run(
        ["docker", "inspect", CONTAINER, "--format", "{{json .NetworkSettings.Networks}}"],
        capture_output=True, text=True, check=True).stdout
    if f'"{NETWORK}"' not in joined:
        subprocess.run(["docker", "network", "connect", "--alias", HOST, NETWORK, CONTAINER],
                       check=True)
    print(f"on {NETWORK} as {HOST}")


def trino_catalog(coordinator: str) -> None:
    """The source's catalog in the coordinator's file store, as `CREATE
    CATALOG` would write it (quality-rules-trino's `create_catalog`): no
    secret, the user and password come as each statement's extra
    credentials. Trino reads its store at start: the coordinator restarts."""
    props = (f"connector.name=sqlserver\n"
             f"connection-url=jdbc:sqlserver://{HOST}:1433;databaseName={DATABASE};encrypt=false\n"
             "user-credential-name=user\npassword-credential-name=password\n"
             "unsupported-type-handling=CONVERT_TO_VARCHAR\n")
    path = f"/data/trino/catalog/src_{SOURCE}.properties"
    subprocess.run(["docker", "exec", "-i", coordinator, "bash", "-c", f"cat > {path}"],
                   input=props, text=True, check=True)
    subprocess.run(["docker", "restart", coordinator], check=True, capture_output=True)
    print(f"catalog src_{SOURCE} in {coordinator}'s store; restarted")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--no-load", action="store_true", help="keep the tables as they are")
    parser.add_argument("--trino-catalog", metavar="CONTAINER",
                        help="write the source's catalog into this coordinator's store")
    args = parser.parse_args()
    files = sorted(DATA.glob("*.parquet"))
    if not files:
        sys.exit(f"no Parquet files in {DATA}")
    values = passwords()
    sa, reader = values["SQLSERVER_SA_PASSWORD"], values["SQLSERVER_READER_PASSWORD"]
    subprocess.run([*STACK, "up", "-d"], check=True, env={**os.environ, **values})
    for _ in range(60):
        probe = subprocess.run(
            ["docker", "exec", "-e", "SQLCMDPASSWORD", CONTAINER, "/opt/mssql-tools18/bin/sqlcmd",
             "-C", "-S", "localhost", "-U", "sa", "-Q", "SELECT 1"],
            env={**os.environ, "SQLCMDPASSWORD": sa}, capture_output=True, check=False)
        if probe.returncode == 0:
            break
        time.sleep(2)
    version = sql(sa, "SELECT CAST(SERVERPROPERTY('ProductVersion') AS varchar(20));")
    print(f"SQL Server {version}")
    if NETWORK:
        join_network()
    quoted = reader.replace("'", "''")
    sql(sa, f"IF DB_ID('{DATABASE}') IS NULL CREATE DATABASE {DATABASE};")
    sql(sa, f"IF SUSER_ID('{READER}') IS NULL CREATE LOGIN {READER} WITH PASSWORD = '{quoted}' "
            f"ELSE ALTER LOGIN {READER} WITH PASSWORD = '{quoted}';")
    sql(sa, f"IF USER_ID('{READER}') IS NULL CREATE USER {READER} FOR LOGIN {READER}; "
            f"GRANT SELECT ON SCHEMA::dbo TO {READER};", DATABASE)
    if not args.no_load:
        scratch = Path(tempfile.mkdtemp(prefix="qd-sqlserver-"))
        try:
            print(f"{DATABASE}, read by {READER} (SELECT on dbo only):")
            for parquet in files:
                started = time.monotonic()
                load(sa, parquet, scratch)
                print(f"    in {time.monotonic() - started:.1f} s")
        finally:
            shutil.rmtree(scratch, ignore_errors=True)
    if args.trino_catalog:
        trino_catalog(args.trino_catalog)
    if TOKEN_FILE or env().get("ADMIN_BOOTSTRAP_EMAIL"):
        register(reader)
    else:
        print(f"source {SOURCE} not registered: no QD_API_TOKEN_FILE")


if __name__ == "__main__":
    main()
