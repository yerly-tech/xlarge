use super::*;

#[test]
fn a_verifier_is_checked_against_its_challenge() {
    // RFC 7636, appendix B.
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    assert!(verifies(verifier, challenge));
    assert!(!verifies(
        verifier,
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cN"
    ));
    assert!(
        !verifies("short", challenge),
        "a verifier too short to be one"
    );
}

#[test]
fn a_loopback_address_matches_on_any_port_and_nothing_else_does() {
    let registered = vec![
        "http://localhost/callback".to_string(),
        "https://claude.ai/api/mcp/auth_callback".to_string(),
    ];
    assert!(sends_back_to(&registered, "http://localhost:3118/callback"));
    assert!(sends_back_to(
        &registered,
        "https://claude.ai/api/mcp/auth_callback"
    ));
    assert!(!sends_back_to(
        &registered,
        "http://localhost:3118/elsewhere"
    ));
    assert!(!sends_back_to(
        &registered,
        "https://claude.ai:444/api/mcp/auth_callback"
    ));
    assert!(!sends_back_to(
        &registered,
        "https://evil.example/api/mcp/auth_callback"
    ));
    assert!(
        !sends_back_to(&registered, "http://127.0.0.1:3118/callback"),
        "another host"
    );
}

#[test]
fn only_https_and_loopback_are_addresses_to_send_somebody_back_to() {
    assert!(may_be_sent_back_to(
        "https://claude.ai/api/mcp/auth_callback"
    ));
    assert!(may_be_sent_back_to("http://127.0.0.1:9000/cb"));
    assert!(!may_be_sent_back_to(
        "http://claude.ai/api/mcp/auth_callback"
    ));
    assert!(!may_be_sent_back_to("https://claude.ai/cb#fragment"));
    assert!(!may_be_sent_back_to("https://user:pass@claude.ai/cb"));
    assert!(!may_be_sent_back_to("javascript:alert(1)"));
}

#[test]
fn an_address_on_this_machine_is_http_and_any_other_https() {
    assert_eq!(
        origin_of("acme.localhost:8080"),
        "http://acme.localhost:8080"
    );
    assert_eq!(
        origin_of("Demo-3.XL.yerly.app"),
        "https://demo-3.xl.yerly.app"
    );
}

#[test]
fn the_answer_goes_back_with_the_state_and_who_answered() {
    let sent = sent_back(
        "https://claude.ai/api/mcp/auth_callback?x=1",
        &[("code", "abc")],
        Some("s t"),
        "https://demo-3.xl.yerly.app",
    )
    .expect("an address");
    assert_eq!(
        sent,
        "https://claude.ai/api/mcp/auth_callback?x=1&code=abc&state=s+t&iss=https%3A%2F%2Fdemo-3.xl.yerly.app"
    );
}
