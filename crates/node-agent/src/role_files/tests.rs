use super::*;
use crate::testing::TempDir;

fn file(path: &str, bytes: &[u8]) -> RoleFile {
    RoleFile {
        path: path.into(),
        sha256: Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        content_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        executable: false,
    }
}

fn module(name: &str, files: Vec<RoleFile>) -> RoleModule {
    RoleModule {
        name: name.into(),
        version: "0.2.1".into(),
        services: vec!["rustfs".into()],
        files,
        env: BTreeMap::new(),
        secrets: BTreeMap::new(),
        uid: me(),
    }
}

/// The uid the tests run as.
fn me() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(TempDir::new().path()).unwrap().uid()
}

/// The agent's directory under `dir`, with a certificate to copy.
fn local(dir: &Path) -> Local {
    let agent = dir.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(agent.join("ca.crt"), "ca").unwrap();
    std::fs::write(agent.join("machine.pem"), "pem").unwrap();
    Local {
        machine_dir: agent.clone(),
        copies: agent.join(crate::machine_copies::DIR),
        hosts: vec![crate::role_hosts::Host {
            names: vec!["qd-master".into()],
            address: "10.0.0.10".into(),
        }],
        docker_gid: None,
        journal_gid: None,
        drives: None,
    }
}

#[test]
fn each_modules_files_go_under_its_folder() {
    let dir = TempDir::new();
    let m = module(
        "lake-rustfs",
        vec![
            file("compose.yml", b"services: {}\n"),
            file("compose/gate.sh", b"#!/bin/sh\n"),
        ],
    );
    place(dir.path(), &[m], &local(dir.path())).unwrap();
    let read = |p: &str| std::fs::read_to_string(dir.path().join("lake-rustfs").join(p)).unwrap();
    assert_eq!(read("compose.yml"), "services: {}\n");
    assert_eq!(read("compose/gate.sh"), "#!/bin/sh\n");
    // Its copy of the machine's certificate, outside its folder.
    let copy = dir
        .path()
        .join("agent/machine-copies/lake-rustfs/machine.pem");
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "pem");
}

#[test]
fn a_file_marked_executable_is_written_0755_and_any_other_0644() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let mut script = file("compose/rustfs-drives.sh", b"#!/bin/sh\n");
    script.executable = true;
    let m = module(
        "lake-rustfs",
        vec![file("compose.yml", b"services: {}\n"), script],
    );
    // A umask that would leave a script unrunnable does not decide it.
    place(dir.path(), std::slice::from_ref(&m), &local(dir.path())).unwrap();
    let mode = |p: &str| {
        let path = dir.path().join("lake-rustfs").join(p);
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    };
    assert_eq!(mode("compose/rustfs-drives.sh"), 0o755);
    assert_eq!(mode("compose.yml"), 0o644);
    // Placed again (a new answer), the modes are the answer's.
    place(dir.path(), &[m], &local(dir.path())).unwrap();
    assert_eq!(mode("compose/rustfs-drives.sh"), 0o755);
    let from_json: RoleFile = serde_json::from_value(serde_json::json!({
        "path": "compose.yml", "sha256": "00", "content_base64": ""
    }))
    .unwrap();
    assert!(!from_json.executable, "a core that does not say");
}

#[test]
fn a_file_that_does_not_check_leaves_the_files_in_use() {
    let dir = TempDir::new();
    place(
        dir.path(),
        &[module(
            "lake-rustfs",
            vec![file("compose.yml", b"services: {}\n")],
        )],
        &local(dir.path()),
    )
    .unwrap();
    let mut wrong = file("compose.yml", b"v2");
    wrong.sha256 = "0".repeat(64);
    for bad in [
        vec![wrong],
        vec![file("../escape.sh", b"x")],
        vec![file("/etc/passwd", b"x")],
    ] {
        assert!(place(dir.path(), &[module("lake-rustfs", bad)], &Local::default()).is_err());
    }
    let kept = std::fs::read_to_string(dir.path().join("lake-rustfs/compose.yml")).unwrap();
    assert_eq!(kept, "services: {}\n");
    assert!(!dir.path().join("lake-rustfs.new").exists());
    assert!(!dir.path().join("escape.sh").exists());
    assert!(place(dir.path(), &[module("../x", vec![])], &Local::default()).is_err());
}

#[test]
fn the_group_of_docker_s_socket_joins_every_module_s_env() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new();
    let socket = dir.path().join("docker.sock");
    std::fs::write(&socket, "").unwrap();
    let gid = std::fs::metadata(&socket).unwrap().gid();
    assert_eq!(docker_gid(&socket), Some(gid));
    assert_eq!(docker_gid(&dir.path().join("none.sock")), None);
    let mut l = local(dir.path());
    l.docker_gid = docker_gid(&socket);
    let compose = b"services: {}\n";
    let mods = [
        module("lake-rustfs", vec![file("compose.yml", compose)]),
        module("observability", vec![file("compose.yml", compose)]),
    ];
    place(dir.path(), &mods, &l).unwrap();
    for m in ["lake-rustfs", "observability"] {
        let env = std::fs::read_to_string(dir.path().join(m).join(".env")).unwrap();
        let line = format!("QD_DOCKER_GID='{gid}'");
        assert!(env.lines().any(|l| l == line), "{env}");
    }
    l.docker_gid = None;
    place(dir.path(), &mods[..1], &l).unwrap();
    let env = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
    assert!(!env.contains("QD_DOCKER_GID"), "{env}");
}

#[test]
fn the_roles_env_is_the_modules_env_file() {
    let dir = TempDir::new();
    let compose = b"services:\n  rustfs: { image: r }\n";
    let mut m = module("lake-rustfs", vec![file("compose.yml", compose)]);
    m.env
        .insert("IMAGE_GATE".into(), "r.example/gate@sha256:ab".into());
    m.env.insert("QD_CORE_NAME".into(), "app-1".into());
    place(dir.path(), &[m.clone()], &local(dir.path())).unwrap();
    let env = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
    let secrets = dir.path().join("lake-rustfs/secrets");
    let copy = dir.path().join("agent/machine-copies/lake-rustfs");
    assert_eq!(
        env,
        format!(
            "IMAGE_GATE='r.example/gate@sha256:ab'\nQD_CORE_NAME='app-1'\n\
             QD_MACHINE_DIR='{}'\nQD_SECRETS_DIR='{}'\n",
            copy.display(),
            secrets.display()
        )
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let env_file = dir.path().join("lake-rustfs/.env");
        let mode = std::fs::metadata(env_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let hosts = std::fs::read_to_string(dir.path().join("lake-rustfs/hosts.yml")).unwrap();
    assert!(hosts.contains("- \"qd-master:10.0.0.10\""), "{hosts}");
    for (key, value) in [
        ("lower", "x"),
        ("1ST", "x"),
        ("A B", "x"),
        ("QUOTED", "it's"),
        ("LINES", "a\nB=c"),
    ] {
        let mut bad = m.clone();
        bad.env.insert(key.into(), value.into());
        assert!(
            place(dir.path(), &[bad], &Local::default()).is_err(),
            "{key}"
        );
    }
    let kept = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
    assert_eq!(kept, env);
}

#[test]
fn the_roles_secrets_are_files_only_the_roles_uid_reads() {
    let dir = TempDir::new();
    let mut m = module("query-trino", vec![file("compose.yml", b"services: {}\n")]);
    m.secrets.insert(
        "trino-shared-secret".into(),
        SecretValue("invented-value".into()),
    );
    place(dir.path(), &[m.clone()], &local(dir.path())).unwrap();
    let path = dir.path().join("query-trino/secrets/trino-shared-secret");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "invented-value");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o400);
        assert_eq!(std::fs::metadata(&path).unwrap().uid(), m.uid);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
    assert!(!format!("{m:?}").contains("invented-value"));
    let mut bad = m.clone();
    bad.secrets
        .insert("../x".into(), SecretValue("invented-value".into()));
    assert!(place(dir.path(), &[bad], &Local::default()).is_err());
    assert!(path.exists(), "the files in use are kept");
}

fn with_secrets(pairs: &[(&str, &str)]) -> RoleModule {
    let mut m = module("query-trino", vec![file("compose.yml", b"services: {}\n")]);
    for (name, value) in pairs {
        m.secrets
            .insert((*name).into(), SecretValue((*value).into()));
    }
    m
}

fn secrets_on_disk(root: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(root.join("query-trino/secrets"))
        .map(|entries| {
            entries
                .flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (name, std::fs::read_to_string(e.path()).unwrap())
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_answer_without_secrets_keeps_the_ones_on_disk_and_the_fingerprint() {
    let dir = TempDir::new();
    let l = local(dir.path());
    let first = with_secrets(&[("trino-shared-secret", "one"), ("lake-key", "k")]);
    place(dir.path(), &[first], &l).unwrap();
    let before = crate::registry::fingerprint(&dir.path().join("query-trino")).unwrap();
    // The core restarted: it holds no secrets until the agent hands them.
    place(dir.path(), &[with_secrets(&[])], &l).unwrap();
    assert_eq!(
        secrets_on_disk(dir.path()),
        BTreeMap::from([
            ("lake-key".into(), "k".into()),
            ("trino-shared-secret".into(), "one".into())
        ])
    );
    let after = crate::registry::fingerprint(&dir.path().join("query-trino")).unwrap();
    assert_eq!(before, after, "nothing to recreate");
}

#[test]
fn an_answer_with_secrets_rotates_them_and_drops_the_names_it_lost() {
    let dir = TempDir::new();
    let l = local(dir.path());
    place(
        dir.path(),
        &[with_secrets(&[
            ("trino-shared-secret", "one"),
            ("old-key", "k"),
        ])],
        &l,
    )
    .unwrap();
    place(
        dir.path(),
        &[with_secrets(&[("trino-shared-secret", "two")])],
        &l,
    )
    .unwrap();
    assert_eq!(
        secrets_on_disk(dir.path()),
        BTreeMap::from([("trino-shared-secret".into(), "two".into())])
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path().join("query-trino/secrets/trino-shared-secret");
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o400
        );
    }
}

#[test]
fn a_module_that_never_had_secrets_gets_no_folder_of_them() {
    let dir = TempDir::new();
    place(dir.path(), &[with_secrets(&[])], &local(dir.path())).unwrap();
    assert!(!dir.path().join("query-trino/secrets").exists());
}

#[test]
fn the_group_of_the_journal_joins_every_module_s_env() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new();
    let journal = dir.path().join("journal");
    std::fs::create_dir_all(&journal).unwrap();
    let gid = std::fs::metadata(&journal).unwrap().gid();
    assert_eq!(journal_gid(&journal), Some(gid));
    assert_eq!(journal_gid(&dir.path().join("none")), None);
    let mut l = local(dir.path());
    l.journal_gid = journal_gid(&journal);
    let mods = [module(
        "observability",
        vec![file("compose.yml", b"services: {}\n")],
    )];
    place(dir.path(), &mods, &l).unwrap();
    let env = std::fs::read_to_string(dir.path().join("observability/.env")).unwrap();
    assert!(
        env.lines().any(|x| x == format!("QD_JOURNAL_GID='{gid}'")),
        "{env}"
    );
}

#[test]
fn the_drives_qd_join_prepared_join_every_module_s_env() {
    let vars = |count: &'static str, dir: &'static str| {
        move |name: &str| match name {
            "QD_DRIVES" => Some(count.to_string()),
            "QD_DRIVES_DIR" => Some(dir.to_string()),
            _ => None,
        }
    };
    let drives = Drives::from(vars("4", "/var/lib/qd-lake/drives")).unwrap();
    assert_eq!(
        (drives.count, drives.dir.as_str()),
        (4, "/var/lib/qd-lake/drives")
    );
    assert_eq!(Drives::from(vars("0", "/d")), None);
    assert_eq!(Drives::from(vars("33", "/d")), None);
    assert_eq!(Drives::from(vars("4", "relative")), None);
    assert_eq!(Drives::from(vars("", "/d")), None);
    let dir = TempDir::new();
    let mut l = local(dir.path());
    l.drives = Some(drives);
    let mods = [module(
        "lake-rustfs",
        vec![file("compose.yml", b"services: {}\n")],
    )];
    place(dir.path(), &mods, &l).unwrap();
    let env = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
    assert!(env.lines().any(|x| x == "QD_DRIVES='4'"), "{env}");
    assert!(!env.contains("QD_LAKE_DRBD"), "{env}");
    assert!(
        env.lines()
            .any(|x| x == "QD_DRIVES_DIR='/var/lib/qd-lake/drives'"),
        "{env}"
    );
}

#[test]
fn placed_again_the_folders_a_container_mounts_are_kept_and_filled_in_place() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new();
    let first = module(
        "query-trino",
        vec![
            file("compose.yml", b"services: {}\n"),
            file("proxy/dynamic.yml", b"v1\n"),
            file("proxy/entrypoint.sh", b"#!/bin/sh\n"),
            file("proxy/old.yml", b"gone soon\n"),
        ],
    );
    place(dir.path(), &[first], &local(dir.path())).unwrap();
    let at = |p: &str| dir.path().join("query-trino").join(p);
    let inode = |p: &str| std::fs::metadata(at(p)).unwrap().ino();
    let (folder, proxy, script) = (inode(""), inode("proxy"), inode("proxy/entrypoint.sh"));
    // A container's bind mount of `proxy`, as the kernel keeps it: the
    // folder itself, whatever its path names later.
    let mounted = std::fs::File::open(at("proxy")).unwrap();

    let again = module(
        "query-trino",
        vec![
            file("compose.yml", b"services: {}\n"),
            file("proxy/dynamic.yml", b"v2\n"),
            file("proxy/entrypoint.sh", b"#!/bin/sh\n"),
        ],
    );
    place(dir.path(), &[again], &local(dir.path())).unwrap();
    assert_eq!(inode(""), folder, "the module's folder is kept");
    assert_eq!(inode("proxy"), proxy, "a subfolder is kept");
    assert_eq!(
        inode("proxy/entrypoint.sh"),
        script,
        "an unchanged file is left"
    );
    assert_eq!(
        std::fs::read_to_string(at("proxy/dynamic.yml")).unwrap(),
        "v2\n"
    );
    assert!(
        !at("proxy/old.yml").exists(),
        "a file no longer handed is removed"
    );
    assert!(!dir.path().join("query-trino.new").exists());
    // Read through the mount kept from before: the new file.
    let through = format!("/proc/self/fd/{}/dynamic.yml", {
        use std::os::fd::AsRawFd;
        mounted.as_raw_fd()
    });
    assert_eq!(std::fs::read_to_string(through).unwrap(), "v2\n");
}

#[test]
fn a_folder_that_became_a_file_and_back_is_replaced() {
    let dir = TempDir::new();
    let one = module(
        "m",
        vec![file("compose.yml", b"services: {}\n"), file("conf/x", b"1")],
    );
    place(dir.path(), &[one], &local(dir.path())).unwrap();
    let two = module(
        "m",
        vec![file("compose.yml", b"services: {}\n"), file("conf", b"2")],
    );
    place(dir.path(), &[two], &local(dir.path())).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("m/conf")).unwrap(),
        "2"
    );
    let three = module(
        "m",
        vec![file("compose.yml", b"services: {}\n"), file("conf/x", b"3")],
    );
    place(dir.path(), &[three], &local(dir.path())).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("m/conf/x")).unwrap(),
        "3"
    );
}

#[test]
fn a_lake_disk_under_drbd_is_said_to_the_lake_module() {
    let vars = |name: &str| match name {
        "QD_DRIVES" => Some("1".to_string()),
        "QD_DRIVES_DIR" => Some("/var/lib/qd-lake/drives".to_string()),
        "QD_LAKE_DRBD" => Some("1".to_string()),
        _ => None,
    };
    let drives = Drives::from(vars).unwrap();
    assert!(drives.drbd);
    let dir = TempDir::new();
    let mut l = local(dir.path());
    l.drives = Some(drives);
    let mods = [module(
        "lake-rustfs",
        vec![file("compose.yml", b"services: {}\n")],
    )];
    place(dir.path(), &mods, &l).unwrap();
    let env = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
    assert!(env.lines().any(|x| x == "QD_LAKE_DRBD='1'"), "{env}");
}

#[test]
fn the_lakes_pools_go_into_their_file_and_a_new_pool_changes_no_fingerprint() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new();
    let l = local(dir.path());
    let with = |pools: Option<&str>| {
        let mut m = module("lake-rustfs", vec![file("compose.yml", b"services: {}\n")]);
        if let Some(p) = pools {
            m.env.insert(POOLS_ENV.into(), p.into());
        }
        m
    };
    let folder = dir.path().join("lake-rustfs");
    // One disk, no pools: the file is there, empty, for RustFS's mount.
    place(dir.path(), &[with(None)], &l).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join(POOLS_FILE)).unwrap(),
        "\n"
    );
    place(dir.path(), &[with(Some("pool-1:a b c d"))], &l).unwrap();
    let pools_dir = std::fs::metadata(folder.join("lake")).unwrap().ino();
    let before = crate::registry::fingerprint(&folder).unwrap();
    place(
        dir.path(),
        &[with(Some("pool-1:a b c d pool-2:e f g h"))],
        &l,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join(POOLS_FILE)).unwrap(),
        "pool-1:a b c d pool-2:e f g h\n"
    );
    let env = std::fs::read_to_string(folder.join(".env")).unwrap();
    assert!(!env.contains(POOLS_ENV), "not in .env: {env}");
    assert_eq!(
        crate::registry::fingerprint(&folder).unwrap(),
        before,
        "nothing recreated"
    );
    assert_eq!(
        std::fs::metadata(folder.join("lake")).unwrap().ino(),
        pools_dir,
        "the mounted folder is kept"
    );
    // A module without RustFS gets no such folder.
    let mut other = module(
        "observability",
        vec![file("compose.yml", b"services: {}\n")],
    );
    other.services = vec!["alloy".into()];
    place(dir.path(), &[with(None), other], &l).unwrap();
    assert!(!dir.path().join("observability/lake").exists());
}
