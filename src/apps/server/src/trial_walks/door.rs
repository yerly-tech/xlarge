/// Outside the door the business walk stands up inside its own test, plans,
/// the hosted domain and the sign-up terms stay off (spec 173). The suite's
/// servers do not pass them, and a server of one's own does not either. The
/// walk turns the three on only as arguments of that door. The self-host
/// stack sets neither the sign-up terms nor plans.
#[test]
fn plans_the_domain_and_the_terms_stay_off_outside_the_trial_door() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |relative: &str| std::fs::read_to_string(root.join(relative)).expect(relative);
    let switches = [
        "XLARGE_PLANS",
        "XLARGE_DOMAIN",
        "XLARGE_SIGN_UP_TERMS",
        "--plans",
        "--domain",
        "--sign-up-terms",
    ];
    for relative in [
        "src/apps/web/playwright.config.ts",
        "src/apps/web/playwright.helper-off.config.ts",
        "src/apps/web/playwright.helper-no-team.config.ts",
        "src/apps/web/playwright.screens.config.ts",
        "src/apps/web/playwright.sign.config.ts",
    ] {
        let text = read(relative);
        for name in switches {
            assert!(!text.contains(name), "{relative} turns on {name}");
        }
    }

    let journey = read("src/apps/web/tests/journey-business.spec.ts");
    let door_at = journey
        .find("async function startDoor")
        .expect("the trial door");
    let before = &journey[..door_at];
    let after = &journey[door_at..];
    for flag in ["--plans", "--domain", "--sign-up-terms"] {
        assert!(!before.contains(flag), "the payment walk turns on {flag}");
        assert_eq!(
            after.matches(flag).count(),
            1,
            "{flag} belongs only to the trial door"
        );
    }
    assert!(!journey.contains("XLARGE_PLANS"));
    assert!(!journey.contains("XLARGE_DOMAIN"));
    assert!(!journey.contains("XLARGE_SIGN_UP_TERMS"));

    let own = read("deploy/docker-compose.yml");
    for name in ["XLARGE_SIGN_UP_TERMS", "XLARGE_PLANS"] {
        let set = own.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with('#') && trimmed.contains(name)
        });
        assert!(!set, "the self-host stack sets {name}");
    }
}
