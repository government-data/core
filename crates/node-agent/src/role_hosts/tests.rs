use super::*;

const COMPOSE: &str = "services:\n  worker: { image: w }\n  \
    lake-proxy: { image: p, network_mode: \"service:worker\" }\n";

fn host(names: &[&str], address: &str) -> Host {
    Host {
        names: names.iter().map(|n| (*n).to_string()).collect(),
        address: address.into(),
    }
}

#[test]
fn each_name_of_each_machine_goes_on_the_services_with_their_own_network() {
    let services = vec!["worker".to_string(), "lake-proxy".to_string()];
    let hosts = [
        host(
            &["qd-master", "lakegate.qd-master", "trino.qd-master"],
            "10.0.0.10",
        ),
        host(&["lake-1", "admin.lake-1"], "10.0.0.11"),
        host(&["bad name"], "10.0.0.12"),
        host(&["lake-2"], "not an address"),
    ];
    let text = override_text(COMPOSE, &services, &hosts).unwrap();
    assert_eq!(
        text,
        "services:\n  worker:\n    extra_hosts:\n      \
         - \"qd-master:10.0.0.10\"\n      - \"lakegate.qd-master:10.0.0.10\"\n      \
         - \"trino.qd-master:10.0.0.10\"\n      - \"lake-1:10.0.0.11\"\n      \
         - \"admin.lake-1:10.0.0.11\"\n"
    );
    let none = override_text(COMPOSE, &services, &[]).unwrap();
    assert_eq!(none, "services:\n  worker:\n    extra_hosts: []\n");
    let only_shared = override_text(COMPOSE, &["lake-proxy".into()], &hosts).unwrap();
    assert_eq!(only_shared, "services: {}\n");
    assert!(override_text("services: [", &services, &hosts).is_err());
}

const DOCKER_HOSTS: &str = "127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost\n\
    127.0.0.1\ttrino-worker\n10.0.0.11\tlake-1\n172.18.0.4\tabc123\n";

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

fn entry(name: &str, address: &str) -> (String, String) {
    (name.into(), address.into())
}

#[test]
fn a_hosts_file_gets_the_names_in_a_block_and_keeps_docker_s_own_lines() {
    assert_eq!(
        patched(DOCKER_HOSTS, &[entry("lake-1", "10.0.0.11")], &set(&[])),
        None,
        "resolved as wanted"
    );
    let joined = patched(
        DOCKER_HOSTS,
        &[
            entry("lake-1", "10.0.0.11"),
            entry("trino-worker-2", "10.0.0.13"),
        ],
        &set(&["lake-1"]),
    )
    .unwrap();
    assert_eq!(
        joined,
        format!(
            "127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost\n127.0.0.1\ttrino-worker\n\
             172.18.0.4\tabc123\n{BEGIN}\n10.0.0.11\tlake-1\n10.0.0.13\ttrino-worker-2\n{END}\n"
        )
    );
    assert_eq!(
        patched(
            &joined,
            &[
                entry("lake-1", "10.0.0.11"),
                entry("trino-worker-2", "10.0.0.13")
            ],
            &set(&[])
        ),
        None
    );
    let retired = patched(&joined, &[entry("lake-1", "10.0.0.11")], &set(&[])).unwrap();
    assert!(!retired.contains("trino-worker-2"), "{retired}");
    assert!(
        retired.contains("127.0.0.1\ttrino-worker\n"),
        "its own name stays"
    );
    let gone = patched(DOCKER_HOSTS, &[], &set(&["lake-1"])).unwrap();
    assert!(!gone.contains("lake-1"), "{gone}");
}

#[test]
fn the_names_of_hosts_yml_are_read_back() {
    let dir = crate::testing::TempDir::new();
    assert!(names_in(dir.path()).is_empty());
    let hosts = [host(&["Lake-1", "a.lake-1"], "10.0.0.11")];
    std::fs::write(dir.path().join("compose.yml"), COMPOSE).unwrap();
    write(dir.path(), &["worker".into()], &hosts).unwrap();
    assert_eq!(names_in(dir.path()), set(&["lake-1", "a.lake-1"]));
}
