//! Shared integration-test harness.
//!
//! [`spawn_test_db`] starts a fresh, ephemeral Postgres container via
//! `testcontainers`, applies every one of `infrastructure`'s embedded
//! migrations against it, and hands back a connected pool. Call it once per
//! test: each call gets its own container, so tests run on a schema no other
//! test has ever touched — no manual `docker run`, no shared database, no
//! cross-test bleed. Requires a running Docker daemon.

pub mod lake;
pub mod lake_admin;
pub mod tls;

use sqlx::PgPool;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ImageExt};
use testcontainers_modules::postgres::Postgres;

/// The Postgres image the tests run on, as `(name, tag)`.
///
/// It must match the installation's image, `services.postgres.image` in
/// `infra/postgres/docker-compose.yml`, so a migration that is valid on one
/// major version but not the other fails here and not in production.
const POSTGRES_IMAGE: (&str, &str) = ("postgres", "16-alpine");

/// A live ephemeral Postgres instance backing one test.
///
/// Keep this bound for the duration of the test (e.g. `let db =
/// spawn_test_db().await;`) — dropping it stops and removes the container.
/// Binding it to `_` drops it immediately and the pool stops working.
pub struct TestDb {
    _container: ContainerAsync<Postgres>,
    /// A pool connected to the fresh, migrated database.
    pub pool: PgPool,
}

impl std::fmt::Debug for TestDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestDb").finish_non_exhaustive()
    }
}

/// Start a fresh Postgres container, migrate it, and connect a pool to it.
///
/// # Panics
///
/// Panics if Docker is unavailable, the container fails to start, or the
/// connection/migration step fails — any of which means the test environment
/// itself is broken, not the code under test, so failing loudly and early is
/// preferable to a confusing downstream assertion failure.
pub async fn spawn_test_db() -> TestDb {
    let (name, tag) = POSTGRES_IMAGE;
    let container = Postgres::default()
        .with_name(name)
        .with_tag(tag)
        .start()
        .await
        .expect("failed to start ephemeral postgres container — is Docker running?");
    let port = container
        .get_host_port_ipv4(5432)
        .await
        .expect("failed to read the mapped postgres port");
    let url = format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres");

    let pool = PgPool::connect(&url)
        .await
        .expect("failed to connect to the ephemeral postgres container");
    infrastructure::run_migrations(&pool)
        .await
        .expect("failed to run migrations against the ephemeral postgres container");

    TestDb {
        _container: container,
        pool,
    }
}

/// The options to connect as in production: a role without superuser or
/// BYPASSRLS that owns the tables of `public`, as the application's role
/// does. The container's superuser is the one of [`TestDb::pool`].
///
/// # Panics
///
/// If the role cannot be set up (the test environment is broken).
pub async fn app_role(db: &TestDb) -> sqlx::postgres::PgConnectOptions {
    let admin = &db.pool;
    for sql in [
        "CREATE ROLE app LOGIN PASSWORD 'app' NOSUPERUSER NOBYPASSRLS",
        "GRANT USAGE ON SCHEMA public TO app",
        "GRANT ALL ON ALL TABLES IN SCHEMA public TO app",
        "GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO app",
    ] {
        sqlx::query(sql).execute(admin).await.expect(sql);
    }
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.tables
          WHERE table_type = 'BASE TABLE' AND table_schema = 'public'",
    )
    .fetch_all(admin)
    .await
    .expect("list the tables");
    for table in tables {
        sqlx::query(&format!("ALTER TABLE {table} OWNER TO app"))
            .execute(admin)
            .await
            .expect("hand the tables to the app's role");
    }
    (*admin.connect_options())
        .clone()
        .username("app")
        .password("app")
}
