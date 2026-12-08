//! Port des tests de `internal/watch/forwarders_test.go`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use k9s_watch::{Forwarder, Forwarders};

#[derive(Default)]
struct NoOp {
    stops: AtomicUsize,
}

impl Forwarder for NoOp {
    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
    fn id(&self) -> String {
        String::new()
    }
    fn container(&self) -> String {
        String::new()
    }
    fn port(&self) -> String {
        String::new()
    }
    fn address(&self) -> String {
        String::new()
    }
    fn fqn(&self) -> String {
        String::new()
    }
    fn active(&self) -> bool {
        false
    }
    fn set_active(&self, _: bool) {}
    fn age(&self) -> SystemTime {
        SystemTime::now()
    }
    fn has_port_mapping(&self, _: &str) -> bool {
        false
    }
}

fn ff(keys: &[&str]) -> Forwarders {
    keys.iter()
        .map(|k| {
            (
                (*k).to_owned(),
                Arc::new(NoOp::default()) as Arc<dyn Forwarder>,
            )
        })
        .collect()
}

#[test]
fn is_pod_forwarded() {
    let cases = [
        ("happy", "ns1/p1||8080:8080", "ns1/p1", true),
        ("dud", "ns1/p1||8080:8080", "ns1/p2", false),
        ("sub", "ns1/freddy||8080:8080", "ns1/fred", false),
    ];
    for (name, key, fqn, want) in cases {
        assert_eq!(ff(&[key]).is_pod_forwarded(fqn), want, "{name}");
    }
}

#[test]
fn is_container_forwarded() {
    let cases = [
        ("happy", "ns1/p1|c1|8080:8080", "ns1/p1", "c1", true),
        ("dud", "ns1/p1|c1|8080:8080", "ns1/p1", "c2", false),
        ("sub", "ns1/freddy|c1|8080:8080", "ns1/fred", "c1", false),
    ];
    for (name, key, fqn, co, want) in cases {
        assert_eq!(ff(&[key]).is_container_forwarded(fqn, co), want, "{name}");
    }
}

#[test]
fn kill() {
    let three = [
        "ns1/p1|c1|8080:8080",
        "ns1/p1_1|c1|8080:8080",
        "ns1/p2|c1|8080:8080",
    ];
    let multi = [
        "ns1/p1|c1|8080:8080",
        "ns1/p1|c2|8081:8081",
        "ns1/p2|c1|8080:8080",
    ];
    let cases: [(&str, &[&str], &str, usize); 7] = [
        ("partial_match", &three, "ns1/p1", 1),
        ("partial_no_match", &three, "ns1/p", 0),
        ("path_sub", &three, "ns1/p1", 1),
        ("partial_multi", &multi, "ns1/p1", 2),
        ("full_match", &three, "ns1/p1|c1|8080:8080", 1),
        ("full_no_match_co", &three, "ns1/p1|c2|8080:8080", 0),
        ("full_no_match_ports", &three, "ns1/p1|c1|8081:8080", 0),
    ];
    for (name, keys, path, kills) in cases {
        let mut f = ff(keys);
        assert_eq!(f.kill(path), kills, "{name}");
        assert_eq!(f.len(), keys.len() - kills, "{name}");
    }
}

#[test]
fn delete_all_stops_every_forwarder() {
    let a = Arc::new(NoOp::default());
    let b = Arc::new(NoOp::default());
    let mut f: Forwarders = [
        (
            "ns1/a|c|1:1".to_owned(),
            Arc::clone(&a) as Arc<dyn Forwarder>,
        ),
        (
            "ns1/b|c|1:1".to_owned(),
            Arc::clone(&b) as Arc<dyn Forwarder>,
        ),
    ]
    .into_iter()
    .collect();
    f.delete_all();
    assert!(f.is_empty());
    assert_eq!(a.stops.load(Ordering::SeqCst), 1);
    assert_eq!(b.stops.load(Ordering::SeqCst), 1);
}
