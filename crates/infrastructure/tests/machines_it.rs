//! The machines and their join tokens on Postgres (decisions 0029, 0066),
//! connected as the application's role. The rules of the use cases are
//! tested over memory in `application`; here, what the SQL holds: a token
//! used once and within its hour, of two redemptions one, names, the
//! transitions and the serial in use. Needs Docker.

mod machines {
    use std::time::{Duration, SystemTime};

    use auth_gateway::{
        is_join_token, JoinTokenMint, Machine, MachineChange, MachineId, MachineRegistry,
        MachineRole, MachineState, NewJoinToken, RedeemRefusal,
    };
    use domain::AdminId;
    use infrastructure::{PgMachines, RingJoinTokenMint};
    use sqlx::postgres::PgPoolOptions;
    use sqlx::PgPool;
    use MachineState::{Approved, Draining, Pending, Retired};

    const HOUR: Duration = Duration::from_secs(3600);

    fn admin() -> AdminId {
        AdminId::new("00000000-0000-0000-0000-0000000000ad")
    }

    fn t0() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    async fn app_pool(db: &testkit::TestDb) -> PgPool {
        PgPoolOptions::new()
            .max_connections(4)
            .connect_with(testkit::app_role(db).await)
            .await
            .unwrap()
    }

    /// A token for a worker of `pool`; returns its hash, which is what
    /// `redeem` takes.
    async fn issue(reg: &PgMachines, pool: Option<&str>, expires_at: SystemTime) -> String {
        let mint = RingJoinTokenMint::new();
        let token = mint.mint().unwrap();
        reg.issue_token(&NewJoinToken {
            token_hash: mint.hash(&token),
            role: MachineRole::TrinoWorker,
            pool: pool.map(str::to_string),
            node: None,
            created_by: admin(),
            expires_at,
        })
        .await
        .unwrap();
        mint.hash(&token)
    }

    async fn join(reg: &PgMachines, name: &str) -> Machine {
        let hash = issue(reg, Some("default"), t0() + HOUR).await;
        reg.redeem(&hash, name, t0()).await.unwrap().unwrap()
    }

    async fn to(reg: &PgMachines, m: &Machine, state: MachineState) -> MachineChange {
        reg.transition(&m.id, state, &admin(), t0()).await.unwrap()
    }

    #[tokio::test]
    async fn machines_join_and_live_their_whole_life() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let mint = RingJoinTokenMint::new();
        let token = mint.mint().unwrap();
        assert!(is_join_token(&token));
        let new = NewJoinToken {
            token_hash: mint.hash(&token),
            role: MachineRole::TrinoWorker,
            pool: None,
            node: None,
            created_by: admin(),
            expires_at: t0() + HOUR,
        };
        let token_id = reg.issue_token(&new).await.unwrap();

        let m = reg.redeem(&new.token_hash, "trino-1", t0()).await.unwrap();
        let m = m.unwrap();
        assert_eq!(
            (m.state, m.role, m.pool.as_deref()),
            (Pending, MachineRole::TrinoWorker, None)
        );
        let (stored, used_by): (String, Option<String>) = sqlx::query_as(
            "SELECT token_hash, machine_id::text FROM join_tokens WHERE id = $1::uuid",
        )
        .bind(&token_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(stored, new.token_hash);
        assert_ne!(stored, token);
        assert_eq!(used_by.as_deref(), Some(m.id.as_str()));

        let MachineChange::Done(a) = to(&reg, &m, Approved).await else {
            panic!("pending → approved");
        };
        assert_eq!(
            (a.approved_at, a.approved_by.clone()),
            (Some(t0()), Some(admin()))
        );
        let MachineChange::Done(r) = to(&reg, &m, Retired).await else {
            panic!("approved → retired");
        };
        assert_eq!(
            (r.retired_at, r.retired_by.clone()),
            (Some(t0()), Some(admin()))
        );
        assert_eq!(
            reg.find(&m.id).await.unwrap().map(|m| m.state),
            Some(Retired)
        );
        assert_eq!(reg.find_live("trino-1").await.unwrap(), None);
        assert_eq!(reg.list().await.unwrap(), [*r]);
    }

    #[tokio::test]
    async fn machines_tokens_work_once_and_within_their_hour() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let refused = Err(RedeemRefusal::Token);

        let hash = issue(&reg, None, t0() + HOUR).await;
        assert!(reg.redeem(&hash, "w-1", t0()).await.unwrap().is_ok());
        assert_eq!(reg.redeem(&hash, "w-2", t0()).await.unwrap(), refused);

        let hash = issue(&reg, None, t0() + HOUR).await;
        assert_eq!(
            reg.redeem(&hash, "w-3", t0() + HOUR).await.unwrap(),
            refused
        );
        let ok = reg.redeem(&hash, "w-3", t0() + HOUR - Duration::from_secs(1));
        assert!(ok.await.unwrap().is_ok());

        let hash = issue(&reg, None, t0() - Duration::from_secs(1)).await;
        assert_eq!(reg.redeem(&hash, "w-4", t0()).await.unwrap(), refused);
        assert_eq!(
            reg.redeem(&"0".repeat(64), "w-5", t0()).await.unwrap(),
            refused
        );
        assert_eq!(reg.list().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn machines_of_two_redemptions_of_one_token_one_wins() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        for round in 0..10 {
            let hash = issue(&reg, None, t0() + HOUR).await;
            let (a, b) = (format!("a-{round}"), format!("b-{round}"));
            let (one, two) = tokio::join!(reg.redeem(&hash, &a, t0()), reg.redeem(&hash, &b, t0()));
            let outcomes = [one.unwrap(), two.unwrap()];
            let won = outcomes.iter().filter(|o| o.is_ok()).count();
            assert_eq!(won, 1, "round {round}: {outcomes:?}");
            assert!(outcomes.contains(&Err(RedeemRefusal::Token)));
        }
        assert_eq!(reg.list().await.unwrap().len(), 10);
    }

    #[tokio::test]
    async fn machines_names_belong_to_one_live_machine() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let first = join(&reg, "worker-01").await;

        let hash = issue(&reg, None, t0() + HOUR).await;
        let taken = reg.redeem(&hash, "worker-01", t0()).await;
        assert_eq!(taken.unwrap(), Err(RedeemRefusal::NameTaken));
        // The refusal left the token unused.
        let other = reg.redeem(&hash, "worker-02", t0()).await.unwrap();
        assert_eq!(other.unwrap().name, "worker-02");

        // Two tokens racing for one name: one machine.
        let (h1, h2) = (
            issue(&reg, None, t0() + HOUR).await,
            issue(&reg, None, t0() + HOUR).await,
        );
        let (one, two) = tokio::join!(
            reg.redeem(&h1, "worker-03", t0()),
            reg.redeem(&h2, "worker-03", t0())
        );
        let outcomes = [one.unwrap(), two.unwrap()];
        assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1);
        assert!(outcomes.contains(&Err(RedeemRefusal::NameTaken)));

        // A retired machine's name joins again.
        to(&reg, &first, Retired).await;
        let again = join(&reg, "worker-01").await;
        assert_ne!(again.id, first.id);
        assert_eq!(reg.find_live("worker-01").await.unwrap(), Some(again));
    }

    /// A machine brought to `state` along the allowed path.
    async fn machine_in(reg: &PgMachines, name: &str, state: MachineState) -> Machine {
        let m = join(reg, name).await;
        let path: &[MachineState] = match state {
            Pending => &[],
            Approved => &[Approved],
            Draining => &[Approved, Draining],
            Retired => &[Retired],
        };
        for step in path {
            assert!(matches!(to(reg, &m, *step).await, MachineChange::Done(_)));
        }
        m
    }

    #[tokio::test]
    async fn machines_move_only_as_allowed() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let mut n = 0;
        for from in MachineState::ALL {
            for target in MachineState::ALL {
                n += 1;
                let m = machine_in(&reg, &format!("m-{n}"), from).await;
                let change = to(&reg, &m, target).await;
                if from.may_become(target) {
                    let MachineChange::Done(moved) = change else {
                        panic!("{from:?} → {target:?}: {change:?}");
                    };
                    assert_eq!(moved.state, target);
                } else {
                    assert_eq!(
                        change,
                        MachineChange::NotAllowed(from),
                        "{from:?} → {target:?}"
                    );
                }
            }
        }
        for unknown in ["00000000-0000-0000-0000-00000000dead", "not-a-uuid"] {
            let id = MachineId::new(unknown);
            let change = reg.transition(&id, Approved, &admin(), t0()).await;
            assert_eq!(change.unwrap(), MachineChange::NotFound);
        }
    }

    #[tokio::test]
    async fn machines_keep_the_serial_in_use_until_retired() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let m = join(&reg, "worker-01").await;
        let serial = |reg: &PgMachines| {
            let reg = reg.clone();
            async move {
                reg.find_live("worker-01")
                    .await
                    .unwrap()
                    .and_then(|m| m.cert_serial)
            }
        };
        assert_eq!(serial(&reg).await, None);

        let end = t0() + Duration::from_secs(86_400);
        let change = reg.record_certificate(&m.id, "0a1b", end).await.unwrap();
        let MachineChange::Done(with) = change else {
            panic!("a pending machine takes a certificate");
        };
        assert_eq!(with.cert_not_after, Some(end));
        assert_eq!(serial(&reg).await.as_deref(), Some("0a1b"));
        reg.record_certificate(&m.id, "ff", end).await.unwrap();
        assert_eq!(serial(&reg).await.as_deref(), Some("ff"));

        to(&reg, &m, Retired).await;
        assert_eq!(serial(&reg).await, None);
        let refused = reg.record_certificate(&m.id, "ee", end).await;
        assert_eq!(refused.unwrap(), MachineChange::NotAllowed(Retired));
    }

    #[tokio::test]
    async fn ending_a_machines_sessions_needs_its_privileges() {
        use auth_gateway::MachineSessions;
        use infrastructure::PgMachineSessions;
        let db = testkit::spawn_test_db().await;
        let app = app_pool(&db).await;
        let refused = PgMachineSessions::new(app.clone()).end("worker-01").await;
        assert!(refused
            .unwrap_err()
            .to_string()
            .contains("pg_signal_backend"));
        sqlx::query("GRANT pg_read_all_stats, pg_signal_backend TO app")
            .execute(&db.pool)
            .await
            .unwrap();
        let sessions = PgMachineSessions::new(app);
        assert_eq!(sessions.end("worker-01").await.unwrap(), 0, "none open");
        assert_eq!(sessions.end("Bad Name").await.unwrap(), 0);
    }

    /// The application VM's machine (0066, points 15 and 16) is stored as
    /// any other, but no join token is ever for its role.
    #[tokio::test]
    async fn the_application_vm_is_a_machine_that_never_joins() {
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        sqlx::query(
            "INSERT INTO machines (name, role, state) VALUES ('qd-app', 'app', 'approved')",
        )
        .execute(&db.pool)
        .await
        .expect("the role app is a machine's");
        let app = reg.find_live("qd-app").await.unwrap().unwrap();
        assert_eq!((app.role, app.state), (MachineRole::App, Approved));

        let mint = RingJoinTokenMint::new();
        let for_app = NewJoinToken {
            token_hash: mint.hash(&mint.mint().unwrap()),
            role: MachineRole::App,
            pool: None,
            node: None,
            created_by: admin(),
            expires_at: t0() + HOUR,
        };
        let token = reg.issue_token(&for_app).await;
        assert!(token.is_err(), "no join token for app");
    }

    /// A lake machine's drives, and the lake's pool plans (finding 8 of the
    /// load test of 2026-12-09): planned once by name, in order, formed
    /// once with its drives.
    #[tokio::test]
    async fn machines_drives_and_the_lake_s_pool_plans() {
        use auth_gateway::PoolPlans;
        use infrastructure::PgPoolPlans;
        let db = testkit::spawn_test_db().await;
        let pool = app_pool(&db).await;
        let reg = PgMachines::new(pool.clone());
        let m = join(&reg, "lake-1").await;
        assert_eq!(m.drives, None);
        reg.record_drives(&m.id, 4).await.unwrap();
        assert_eq!(reg.find(&m.id).await.unwrap().unwrap().drives, Some(4));
        assert!(
            reg.record_drives(&m.id, 33).await.is_err(),
            "1 to 32 drives"
        );

        let plans = PgPoolPlans::new(pool);
        let two = ["lake-2".to_string(), "lake-3".to_string()];
        assert!(plans.define("more", &two, &admin(), t0()).await.unwrap());
        assert!(!plans
            .define("more", &two[..1], &admin(), t0())
            .await
            .unwrap());
        assert!(plans
            .define("third", &two[..1], &admin(), t0())
            .await
            .unwrap());
        assert!(plans.define("main", &two, &admin(), t0()).await.is_err());
        plans.formed("more", 2, t0() + HOUR).await.unwrap();
        plans.formed("more", 4, t0() + HOUR + HOUR).await.unwrap();
        let all = plans.all().await.unwrap();
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["more", "third"]);
        assert_eq!(all[0].nodes, two);
        let formed = all[0].formed.unwrap();
        assert_eq!((formed.drives, formed.at), (2, t0() + HOUR));
        assert_eq!(all[1].formed, None);
        assert_eq!((all[0].decommissioning, all[0].removed), (None, None));

        // Taken out (core decision 0108): only a formed pool, once.
        assert!(!plans.decommissioning("third", Some(t0())).await.unwrap());
        assert!(!plans.removed("third", t0()).await.unwrap());
        let later = t0() + HOUR + HOUR;
        assert!(plans.decommissioning("more", Some(later)).await.unwrap());
        assert_eq!(plans.all().await.unwrap()[0].decommissioning, Some(later));
        assert!(plans.decommissioning("more", None).await.unwrap());
        assert_eq!(plans.all().await.unwrap()[0].decommissioning, None);
        assert!(plans.removed("more", later + HOUR).await.unwrap());
        assert!(!plans.removed("more", later + HOUR + HOUR).await.unwrap());
        assert!(!plans.decommissioning("more", Some(later)).await.unwrap());
        let more = &plans.all().await.unwrap()[0];
        assert_eq!(more.removed, Some(later + HOUR));
        assert!(!more.in_lake());
    }

    #[tokio::test]
    async fn revoked_certificates_are_kept_once_and_listed_until_they_end() {
        use auth_gateway::RevokedCertificate;
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let one = |serial: &str, until: Option<SystemTime>, reason: &str| RevokedCertificate {
            serial: serial.into(),
            machine_name: "updater".into(),
            role: MachineRole::Updater,
            not_after: until,
            reason: reason.into(),
        };
        let given = [
            one("AB12", Some(t0() + HOUR), "replaced"),
            one("cd34", None, "restored"),
        ];
        assert_eq!(
            reg.revoke_certificates(&given, t0()).await.unwrap(),
            [true, true]
        );
        assert_eq!(
            reg.revoke_certificates(&given[..1], t0()).await.unwrap(),
            [false]
        );
        let listed = reg.revoked_certificates(t0()).await.unwrap();
        let serials: Vec<_> = listed.iter().map(|r| r.serial.as_str()).collect();
        assert_eq!(serials, ["ab12", "cd34"]);
        assert_eq!(listed[0].role, MachineRole::Updater);
        assert_eq!(listed[0].not_after, Some(t0() + HOUR));
        let later = reg.revoked_certificates(t0() + HOUR * 2).await.unwrap();
        assert_eq!(later.len(), 1, "an ended certificate is not listed");
        assert_eq!(later[0].reason, "restored");
        // Not a serial: refused by the table.
        assert!(reg
            .revoke_certificates(&[one("not hex", None, "restored")], t0())
            .await
            .is_err());
    }
    #[tokio::test]
    async fn a_machines_revoked_moment_only_moves_later_and_lasts_a_year_and_a_day() {
        use auth_gateway::RevokedBefore;
        let db = testkit::spawn_test_db().await;
        let reg = PgMachines::new(app_pool(&db).await);
        let at = |before: SystemTime| RevokedBefore {
            machine_name: "updater".into(),
            role: MachineRole::Updater,
            before,
            reason: "replaced".into(),
        };
        assert!(reg.revoke_before(&at(t0()), t0()).await.unwrap());
        assert!(
            !reg.revoke_before(&at(t0() - HOUR), t0()).await.unwrap(),
            "earlier: kept"
        );
        assert!(reg.revoke_before(&at(t0() + HOUR), t0()).await.unwrap());
        let app = RevokedBefore {
            machine_name: "qd-master".into(),
            role: MachineRole::App,
            ..at(t0())
        };
        assert!(reg.revoke_before(&app, t0()).await.unwrap());
        let listed = reg.revoked_before(t0()).await.unwrap();
        assert_eq!(listed, [app, at(t0() + HOUR)]);
        let year = HOUR * 24 * 366;
        assert_eq!(reg.revoked_before(t0() + year).await.unwrap().len(), 1);
        assert!(reg
            .revoked_before(t0() + year + HOUR * 2)
            .await
            .unwrap()
            .is_empty());
    }
}
