use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::registry::Registry;

use super::process::{cpu_seconds_of, resident_bytes_of};
use super::{samples, Metrics};

type Jobs = Family<[(&'static str, &'static str); 1], Counter>;

fn registry() -> (Registry, Jobs) {
    let mut registry = Registry::default();
    let jobs = Jobs::default();
    registry.register("qd_test_jobs", "Synthetic jobs.", jobs.clone());
    (registry, jobs)
}

#[test]
fn the_registry_is_rendered_in_the_text_format() {
    let (registry, jobs) = registry();
    jobs.get_or_create(&[("kind", "evaluate")]).inc_by(3);
    let metrics = Metrics::new("api", registry);
    let all = samples(&metrics.render()).unwrap();
    let jobs = all.iter().find(|s| s.name == "qd_test_jobs_total").unwrap();
    assert_eq!(jobs.label("kind"), Some("evaluate"));
    assert!((jobs.value - 3.0).abs() < f64::EPSILON);
}

#[test]
fn the_process_series_carry_the_service_and_nothing_else() {
    let metrics = Metrics::new("worker", Registry::default());
    let all = samples(&metrics.render()).unwrap();
    for name in ["process_cpu_seconds_total", "process_resident_memory_bytes"] {
        let s = all.iter().find(|s| s.name == name).expect(name);
        assert_eq!(s.labels, [("service".to_string(), "worker".to_string())]);
        assert!(s.value >= 0.0);
    }
}

#[test]
fn the_refresh_runs_before_each_answer() {
    let (registry, jobs) = registry();
    let counted = jobs.clone();
    let metrics = Metrics::new("api", registry).with_refresh(move || {
        counted.get_or_create(&[("kind", "tables")]).inc();
    });
    metrics.render();
    metrics.render();
    assert_eq!(jobs.get_or_create(&[("kind", "tables")]).get(), 2);
}

#[test]
fn proc_fields_are_read_after_the_command_name() {
    // A command name with spaces and parentheses, as `comm` may hold.
    let stat = "42 (a (b) c) S 1 42 42 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 3 0 1 2 3";
    assert_eq!(cpu_seconds_of(stat), Some(3.0));
    let status = "Name:\tqd\nVmPeak:\t  2048 kB\nVmRSS:\t  1536 kB\n";
    assert_eq!(resident_bytes_of(status), Some(1536 * 1024));
    assert_eq!(cpu_seconds_of("garbage"), None);
}

#[test]
fn reading_refuses_what_the_text_format_does_not_allow() {
    assert!(samples("qd_x 1\n").is_ok());
    assert!(samples("qd_x{a=\"1\",b=\"q\\\"\"} 2.5\n# EOF\n").is_ok());
    assert!(samples("qd x 1\n").is_err());
    assert!(samples("qd_x{a=1} 1\n").is_err());
    assert!(samples("qd_x{a=\"1\" 1\n").is_err());
    assert!(samples("qd_x one\n").is_err());
    assert!(samples("qd_x 1 1700000000\n").is_err(), "no timestamps");
    assert!(samples("# a free comment\n").is_err());
}
