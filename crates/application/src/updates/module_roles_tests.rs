use sha2::{Digest, Sha256};

use std::collections::BTreeMap;

use super::*;

const IMAGE: &str =
    "123456789012.dkr.ecr.us-east-1.amazonaws.com/government-data/lake-rustfs/rustfs@sha256:\
0000000000000000000000000000000000000000000000000000000000000000";

pub(crate) fn role(name: &str) -> ModuleRole {
    ModuleRole {
        name: name.into(),
        strategy: RoleStrategy::All,
        services: vec!["rustfs".into(), "gate".into()],
        images: vec![IMAGE.into()],
        files: Vec::new(),
        env: BTreeMap::new(),
        uid: None,
        every_machine: false,
    }
}

pub(crate) fn file(path: &str, content: &[u8]) -> RoleFile {
    let sha256 = Sha256::digest(content)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    RoleFile {
        path: path.into(),
        sha256,
        content_base64: base64::engine::general_purpose::STANDARD.encode(content),
        executable: None,
    }
}

#[test]
fn a_file_is_executable_as_the_agent_says_or_by_its_shebang() {
    let script = file("compose/drives.sh", b"#!/bin/sh\nexit 0\n");
    let config = file("compose.yml", b"services: {}\n");
    assert!(script.is_executable(), "#! from an agent that does not say");
    assert!(!config.is_executable());
    let told = RoleFile {
        executable: Some(true),
        ..config.clone()
    };
    assert!(told.is_executable());
    let not = RoleFile {
        executable: Some(false),
        ..script.clone()
    };
    assert!(!not.is_executable(), "the agent's word wins");
    let sent: RoleFile = serde_json::from_value(serde_json::json!({
        "path": "x.sh", "sha256": script.sha256, "content_base64": script.content_base64,
        "executable": false
    }))
    .unwrap();
    assert_eq!(sent.executable, Some(false));
    let kept = serde_json::to_value(&config).unwrap();
    assert!(kept.get("executable").is_none(), "{kept}");
}

#[test]
fn a_role_with_its_images_and_files_passes() {
    let mut lake = role("lake");
    lake.files = vec![file("compose.yml", b"services: {}\n")];
    let mut replica = role("lake-replica");
    replica.strategy = RoleStrategy::One;
    replica.files = lake.files.clone();
    assert_eq!(check(&[lake, replica]), Ok(()));
    assert_eq!(check(&[]), Ok(()), "no roles");
}

#[test]
fn the_wire_reads_one_and_all_and_files_are_optional() {
    let wire = serde_json::json!({
        "name": "lake", "strategy": "one", "services": ["rustfs"], "images": [IMAGE],
    });
    let read: ModuleRole = serde_json::from_value(wire).unwrap();
    assert_eq!(read.strategy, RoleStrategy::One);
    assert!(read.files.is_empty());
    let rolling = serde_json::json!({
        "name": "lake", "strategy": "rolling", "services": ["rustfs"], "images": [IMAGE],
    });
    assert!(serde_json::from_value::<ModuleRole>(rolling).is_err());
}

#[test]
fn bad_names_and_lists_are_refused() {
    let named = |n: &str| check(&[role(n)]);
    assert_eq!(named("Lake"), Err(Refusal::BadName("Lake".into())));
    assert_eq!(named("-lake"), Err(Refusal::BadName("-lake".into())));
    assert!(matches!(named(&"a".repeat(64)), Err(Refusal::BadName(_))));
    assert_eq!(named("app"), Err(Refusal::Reserved("app".into())));
    assert_eq!(named("updater"), Err(Refusal::Reserved("updater".into())));
    assert_eq!(
        check(&[role("lake"), role("lake")]),
        Err(Refusal::Repeated("lake".into()))
    );
    let many: Vec<_> = (0..17).map(|i| role(&format!("r{i}"))).collect();
    assert_eq!(check(&many), Err(Refusal::TooMany));
    for services in [
        vec![],
        vec!["gate".into(), "gate".into()],
        vec!["a b".into()],
    ] {
        let r = ModuleRole {
            services,
            ..role("lake")
        };
        assert_eq!(check(&[r]), Err(Refusal::BadServices("lake".into())));
    }
}

#[test]
fn an_image_not_pinned_by_digest_is_refused() {
    for image in [
        "rustfs:latest",
        "host/government-data/rustfs:1.0",
        "host/government-data/rustfs@sha256:abc",
        "https://host/rustfs@sha256:0000000000000000000000000000000000000000000000000000000000000000",
        "/rustfs@sha256:0000000000000000000000000000000000000000000000000000000000000000",
    ] {
        let r = ModuleRole {
            images: vec![image.into()],
            ..role("lake")
        };
        assert_eq!(check(&[r]), Err(Refusal::BadImages("lake".into())), "{image}");
    }
    let none = ModuleRole {
        images: vec![],
        ..role("lake")
    };
    assert_eq!(check(&[none]), Err(Refusal::BadImages("lake".into())));
}

#[test]
fn a_file_outside_the_module_or_not_matching_its_digest_is_refused() {
    let mut wrong = file("compose.yml", b"a");
    wrong.content_base64 = base64::engine::general_purpose::STANDARD.encode(b"b");
    let mut not_base64 = file("compose.yml", b"a");
    not_base64.content_base64 = "***".into();
    for bad in [
        file("../etc/passwd", b"a"),
        file("/etc/passwd", b"a"),
        file("config//gate.toml", b"a"),
        file("config/./gate.toml", b"a"),
        file("config/gate toml", b"a"),
        file(&"a".repeat(256), b"a"),
        wrong,
        not_base64,
    ] {
        let mut r = role("lake");
        r.files = vec![bad];
        assert_eq!(check(&[r]), Err(Refusal::BadFile("lake".into())));
    }
}

#[test]
fn a_path_is_once_per_role() {
    let mut r = role("lake");
    r.files = vec![file("compose.yml", b"a"), file("compose.yml", b"b")];
    assert_eq!(check(&[r]), Err(Refusal::BadFile("lake".into())));
}

#[test]
fn a_modules_files_weigh_at_most_256_kib_each_counted_once() {
    let half = vec![b'x'; MAX_MODULE_FILES_BYTES / 2];
    let mut lake = role("lake");
    lake.files = vec![file("a.bin", &half), file("b.bin", &half)];
    let mut replica = role("lake-replica");
    replica.files = lake.files.clone();
    assert_eq!(
        check(&[lake.clone(), replica]),
        Ok(()),
        "the same files twice"
    );
    lake.files.push(file("c.bin", b"one byte too many"));
    assert_eq!(check(&[lake]), Err(Refusal::FilesTooLarge));
}

#[test]
fn a_files_debug_does_not_show_its_content() {
    let shown = format!("{:?}", file("compose.yml", b"password: hunter2"));
    assert!(shown.contains("compose.yml"));
    assert!(
        !shown.contains(&base64::engine::general_purpose::STANDARD.encode(b"password: hunter2"))
    );
}

#[test]
fn a_roles_image_values_are_pinned_image_variables() {
    let mut r = role("lake");
    r.env = [("IMAGE_RUSTFS".to_string(), IMAGE.to_string())].into();
    assert_eq!(check(&[r.clone()]), Ok(()));
    for (k, v) in [
        ("IMAGE_", IMAGE),
        ("PASSWORD", IMAGE),
        ("IMAGE_X", "rustfs:latest"),
    ] {
        r.env = [(k.to_string(), v.to_string())].into();
        assert_eq!(
            check(&[r.clone()]),
            Err(Refusal::BadImages("lake".into())),
            "{k}"
        );
    }
}

#[test]
fn a_module_has_at_most_one_every_machine_role() {
    let every = |name: &str| ModuleRole {
        every_machine: true,
        services: vec!["alloy".into()],
        ..role(name)
    };
    assert_eq!(check(&[role("lake"), every("every-machine")]), Ok(()));
    assert_eq!(
        check(&[every("every-machine"), every("all")]),
        Err(Refusal::Repeated("every-machine".into()))
    );
    let wire = serde_json::to_value(role("lake")).unwrap();
    assert!(wire.get("every_machine").is_none(), "left out when false");
    let read: ModuleRole = serde_json::from_value(wire).unwrap();
    assert!(!read.every_machine);
}
