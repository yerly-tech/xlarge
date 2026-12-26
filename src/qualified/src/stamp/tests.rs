use super::*;
use crate::mint::*;
use crate::world::{Clockwork, World};

const MESSAGE: &[u8] = b"a signature value";

fn world() -> World {
    World::new(Scheme::P256)
}

#[test]
fn a_request_carries_the_imprint_the_policy_and_a_nonce() {
    let policy = der::oid(POLICY).expect("a policy");
    let nonce = [0x41; 16];
    let bytes = request(MESSAGE, Some(&policy), &nonce);
    let fields = der::whole(&bytes, der::SEQUENCE)
        .expect("a request")
        .inside()
        .all_any();
    assert_eq!(fields.len(), 5);
    assert_eq!(fields[0].number(), Ok(1));
    assert_eq!(
        fields[1].inside().all_any()[1].body,
        Hash::Sha256.of(MESSAGE)
    );
    assert_eq!(fields[2].body, policy);
    assert_eq!(fields[3].body, nonce);
    assert_eq!(fields[4].body, [0xff], "the certificate is asked for");
    assert_eq!(
        der::whole(&request(MESSAGE, None, &nonce), der::SEQUENCE)
            .expect("a request")
            .inside()
            .all_any()
            .len(),
        4
    );
}

#[test]
fn a_token_proves_its_time_over_its_message() {
    let world = world();
    let token = world.token(MESSAGE, &[5; 16]);
    let stamp = read(&token, MESSAGE).expect("a stamp");
    assert_eq!(stamp.at, NOW);
    assert_eq!(stamp.policy, der::oid(POLICY).expect("a policy"));
    assert!(stamp.answers(&[5; 16]));
    assert!(!stamp.answers(&[6; 16]));
    assert_eq!(read(&token, b"another").err(), Some(Flaw::Wrong));
    for at in 0..token.len() {
        let mut other = token.clone();
        other[at] ^= 1;
        let _ = read(&other, MESSAGE);
        assert!(read(&token[..at], MESSAGE).is_err());
    }
    world.stamping.replace(Clockwork {
        other_message: true,
        ..Clockwork::default()
    });
    let wrong = world.token(MESSAGE, &[5; 16]);
    assert_eq!(read(&wrong, MESSAGE).err(), Some(Flaw::Wrong));
}

#[test]
fn a_certificate_that_is_not_only_for_stamps_does_not_stamp() {
    let world = world();
    let with = |extensions| {
        let holder =
            Draft::new("Stamps", 6, extensions).mint(Scheme::P256, Some(&world.stamp_root));
        let digest = Hash::Sha256.of(MESSAGE);
        read(
            &world.token_by(&holder, &digest, &[5; 16], &Style::default()),
            MESSAGE,
        )
        .map(|stamp| stamp.at)
    };
    assert_eq!(
        with(vec![usage(SIGNS), purpose(true, &[STAMPING])]),
        Ok(NOW)
    );
    for extensions in [
        vec![usage(SIGNS)],
        vec![usage(SIGNS), purpose(false, &[STAMPING])],
        vec![usage(SIGNS), purpose(true, &[STAMPING, ANSWERING])],
        vec![usage(SIGNS), purpose(true, &[ANSWERING])],
        vec![usage(ISSUES), purpose(true, &[STAMPING])],
        vec![authority(None), purpose(true, &[STAMPING])],
    ] {
        assert_eq!(with(extensions), Err(Flaw::Wrong));
    }
}

#[test]
fn only_a_granted_reply_has_a_token() {
    let token = world().token(MESSAGE, &[5; 16]);
    let reply = |status| der::sequence(&[&der::sequence(&[&number(status)]), &token]);
    assert_eq!(granted(&reply(0)), Some(&token[..]));
    assert_eq!(granted(&reply(1)), Some(&token[..]));
    assert_eq!(granted(&reply(2)), None);
    assert_eq!(
        granted(&der::sequence(&[&der::sequence(&[&number(0)])])),
        None
    );
    assert_eq!(granted(b"<html>"), None);
    assert_eq!(granted(&vec![0x30; MAX_REPLY + 1]), None);
}
