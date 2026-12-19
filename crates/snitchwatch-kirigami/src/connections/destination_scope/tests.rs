use super::*;
use crate::connections::filter::ConnectionFilter;
use crate::connections::row_store::RowStore;

fn row(id: &str, process: &str, host: &str, ip: &str, action: Option<&str>) -> ConnectionRow {
    ConnectionRow {
        id: id.to_string(),
        process: process.to_string(),
        process_path: None,
        dst_host: host.to_string(),
        dst_ip: ip.to_string(),
        dst_port: 443,
        protocol: "tcp".to_string(),
        src_ip: None,
        src_port: None,
        direction: "outgoing".to_string(),
        action: action.map(str::to_string),
        bytes_sent: 0,
        bytes_received: 0,
        started_at_ms: 0,
        matched_rule: None,
        auto_answer: None,
        answer_deadline_ms: None,
        deferred: false,
        decided_by_default: false,
    }
}

fn with(scope: Option<DestinationScope>) -> ConnectionFilter {
    let mut filter = ConnectionFilter::default();
    filter.set_destination_scope(scope);
    filter
}

#[test]
fn host_scope_is_exact_not_a_substring() {
    let f = with(DestinationScope::parse("host", "a.com"));
    assert!(f.matches(&row("1", "p", "a.com", "1.1.1.1", None)));
    assert!(
        f.matches(&row("2", "p", "A.COM", "1.1.1.1", None)),
        "host keys are lowercased"
    );
    assert!(!f.matches(&row("3", "p", "data.com", "1.1.1.1", None)));
    assert!(!f.matches(&row("4", "p", "a.com.evil.net", "1.1.1.1", None)));
    assert!(
        !f.matches(&row("5", "p", "www.a.com", "1.1.1.1", None)),
        "a host is not its subdomains"
    );
}

#[test]
fn domain_scope_takes_the_registrable_domain_and_its_hosts() {
    let f = with(DestinationScope::parse("domain", "a.com"));
    assert!(f.matches(&row("1", "p", "a.com", "1.1.1.1", None)));
    assert!(f.matches(&row("2", "p", "x.y.a.com", "1.1.1.1", None)));
    assert!(!f.matches(&row("3", "p", "data.com", "1.1.1.1", None)));
    let f = with(DestinationScope::parse("domain", "example.co.uk"));
    assert!(f.matches(&row("4", "p", "www.example.co.uk", "1.1.1.1", None)));
    assert!(!f.matches(&row("5", "p", "other.co.uk", "1.1.1.1", None)));
}

#[test]
fn ip_only_rows_key_on_the_ip_like_the_group_rows() {
    let f = with(DestinationScope::parse("host", "9.9.9.9"));
    assert!(f.matches(&row("1", "p", "", "9.9.9.9", None)));
    assert!(f.matches(&row("2", "p", "9.9.9.9", "9.9.9.9", None)));
    assert!(!f.matches(&row("3", "p", "", "9.9.9.8", None)));
    // A named host that resolved to that IP is a different destination.
    assert!(!f.matches(&row("4", "p", "dns.example.org", "9.9.9.9", None)));
    let f = with(DestinationScope::parse("domain", "9.9.9.9"));
    assert!(f.matches(&row("5", "p", "", "9.9.9.9", None)));
}

#[test]
fn parse_refuses_what_it_cannot_scope() {
    assert_eq!(DestinationScope::parse("", ""), None);
    assert_eq!(DestinationScope::parse("app", "firefox"), None);
    assert_eq!(DestinationScope::parse("host", ""), None);
    assert_eq!(DestinationScope::parse("host", "   "), None);
    assert_eq!(DestinationScope::parse("host", &"a".repeat(5000)), None);
    let scope = DestinationScope::parse("domain", "a.com").unwrap();
    assert_eq!((scope.kind(), scope.key()), ("domain", "a.com"));
    let scope = DestinationScope::parse("host", "www.a.com").unwrap();
    assert_eq!((scope.kind(), scope.key()), ("host", "www.a.com"));
}

#[test]
fn the_scope_is_part_of_the_filter_identity() {
    let none = ConnectionFilter::default();
    let a = with(DestinationScope::parse("host", "a.com"));
    assert!(!none.is_active());
    assert!(a.is_active());
    assert_ne!(none, a);
    assert_ne!(a, with(DestinationScope::parse("domain", "a.com")));
    assert_eq!(a, with(DestinationScope::parse("host", "a.com")));
    assert!(
        !a.narrows_only_by_collapse(),
        "deltas must take the full projection path"
    );
    assert!(a.summary().contains("a.com"), "{}", a.summary());
}

#[test]
fn scope_combines_with_the_other_narrowing_by_and() {
    let mut f = ConnectionFilter::new("firefox", false);
    f.set_destination_scope(DestinationScope::parse("host", "a.com"));
    assert!(f.matches(&row("1", "firefox", "a.com", "1.1.1.1", None)));
    assert!(!f.matches(&row("2", "curl", "a.com", "1.1.1.1", None)));
    assert!(!f.matches(&row("3", "firefox", "b.com", "1.1.1.1", None)));
    f.set_destination_scope(None);
    assert!(f.matches(&row("3", "firefox", "b.com", "1.1.1.1", None)));
}

#[test]
fn rows_updating_while_the_scope_is_set_enter_and_leave() {
    // The model applies a delta and, the filter not being incremental,
    // recomputes the projection (apply.rs); mirror that here.
    let mut store = RowStore::new();
    store.set_filter(with(DestinationScope::parse("host", "a.com")));
    assert!(!store.is_incremental());
    let apply = |store: &mut RowStore, rows: Vec<ConnectionRow>| {
        store.insert_rows(rows);
        store.recompute_visible();
    };
    let ids = |s: &RowStore| -> Vec<String> {
        (0..s.visible_len())
            .filter_map(|i| s.visible_row(i))
            .map(|r| r.id.clone())
            .collect()
    };
    apply(
        &mut store,
        vec![
            row("1", "firefox", "a.com", "1.1.1.1", None),
            row("2", "curl", "b.com", "1.1.1.2", None),
        ],
    );
    assert_eq!(ids(&store), ["1"]);
    // An update moving row 2 onto the destination brings it in.
    apply(
        &mut store,
        vec![row("2", "curl", "a.com", "1.1.1.2", Some("allow"))],
    );
    assert_eq!(ids(&store), ["1", "2"]);
    // An update moving row 1 away takes it out.
    apply(
        &mut store,
        vec![row("1", "firefox", "elsewhere.org", "1.1.1.1", None)],
    );
    assert_eq!(ids(&store), ["2"]);
    // A brand new row to the destination appears; one elsewhere does not.
    apply(
        &mut store,
        vec![
            row("3", "nc", "a.com", "1.1.1.3", None),
            row("4", "nc", "c.com", "1.1.1.4", None),
        ],
    );
    assert_eq!(ids(&store), ["2", "3"]);
}

#[test]
fn the_background_collapse_is_suspended_while_pivoted() {
    use crate::connections::attention::AttentionFacts;
    use crate::rules::row_store::Rule;
    let recommended = Rule {
        name: "snitchwatch-default-chronyd".to_string(),
        enabled: true,
        action: "allow".to_string(),
        toggleable: Some(true),
        ..Rule::default()
    };
    let facts = AttentionFacts::new(&[recommended], ["/usr/sbin/sshd"]);
    let mut handled = row("1", "sshd", "a.com", "1.1.1.1", Some("allow"));
    handled.process_path = Some("/usr/sbin/sshd".to_string());
    handled.matched_rule = Some("snitchwatch-default-chronyd".to_string());
    assert!(facts.is_handled(&handled), "fixture must be a handled row");

    let mut f = ConnectionFilter::default();
    f.set_attention_facts(std::sync::Arc::new(facts));
    f.set_needs_attention(true);
    assert!(!f.matches(&handled), "collapsed without a pivot");
    f.set_destination_scope(DestinationScope::parse("host", "a.com"));
    assert!(
        f.matches(&handled),
        "the pivot lists every app that connected"
    );
    assert!(
        f.summary().to_lowercase().contains("background"),
        "{}",
        f.summary()
    );
    f.set_destination_scope(None);
    assert!(
        !f.matches(&handled),
        "clearing restores the user's own collapse"
    );
}
