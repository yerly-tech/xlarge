//! A tool we did not write reads what this crate accepts, and this crate
//! accepts what that tool writes.
//!
//! Ignored, because a machine may have no OpenSSL 3 or newer. By name:
//! `just test-lib xlarge-qualified "openssl_tests -- --ignored --nocapture"`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::der;
use crate::evidence::Answers;
use crate::lasting::{Stamper, check_carried, make_lasting};
use crate::loaded::check_loaded;
use crate::mint::*;
use crate::pdf::{Evidence, File, judge, read_tail};
use crate::world::{World, paper};

/// A folder of its own, removed when the test ends.
struct Bench(PathBuf);

impl Bench {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("xlarge-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join(name), bytes).expect("written");
    }

    fn get(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).expect("read")
    }

    /// Run openssl on files in the folder. It has to succeed.
    fn openssl(&self, line: &str) -> String {
        let done = Command::new("openssl")
            .args(line.split_whitespace())
            .current_dir(&self.0)
            .output()
            .expect("openssl is installed");
        let said = [done.stdout, done.stderr].concat();
        let said = String::from_utf8_lossy(&said).into_owned();
        assert!(done.status.success(), "openssl {line}\n{said}");
        said
    }

    fn certificate(&self, name: &str, der: &[u8]) {
        self.put("one.der", der);
        self.openssl(&format!("x509 -inform DER -in one.der -out {name}.pem"));
    }

    /// Have openssl make a key, and certify it in our little world.
    fn holder(&self, name: &str, kind: &str, draft: Draft, issuer: &Holder) -> Holder {
        self.openssl(&format!("genpkey {kind} -out {name}.key"));
        self.openssl(&format!(
            "pkey -in {name}.key -pubout -outform DER -out {name}.pub"
        ));
        let info = Some(self.get(&format!("{name}.pub")));
        let holder = Draft { info, ..draft }.mint(Scheme::P256, Some(issuer));
        self.certificate(name, &holder.der);
        holder
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn first_value(padded: &[u8]) -> Vec<u8> {
    der::definite(padded).expect("a value").0
}

#[test]
#[ignore = "needs OpenSSL 3 or newer on the path"]
fn openssl_agrees_on_every_good_file() {
    let bench = Bench::new("agrees");
    println!("{}", bench.openssl("version").trim());
    for scheme in EVERY_SCHEME {
        let world = World::new(scheme);
        let file = world.load(|message| world.sign_and_stamp(message));
        let file = world
            .about(&file, NOW, |loaded| make_lasting(loaded, &world, &world))
            .expect("made to last");
        world
            .about(&file, NOW + YEAR, check_carried)
            .expect("we accept it");

        bench.certificate("root", &world.root.der);
        bench.certificate("issuer", &world.middle.der);
        bench.certificate("signer", &world.signer.der);
        bench.certificate("stamps", &world.stamp_root.der);
        let original = paper();
        let mut read = File::read(&original, &file).expect("reads");
        let approval = judge(&read).expect("one signature");
        let signed_to = read.bytes.len();
        let tail = read_tail(&mut read, &file).expect("ours");
        let around = |gap: &std::ops::Range<usize>, end: usize| {
            [&file[..gap.start], &file[gap.end..end]].concat()
        };
        let covered = around(&approval.gap, signed_to);
        bench.put("signature.der", &first_value(&approval.contents));
        bench.put("covered.bin", &covered);
        let said = bench.openssl(&format!(
            "cms -verify -cades -binary -inform DER -in signature.der -content covered.bin -CAfile root.pem -purpose any -attime {NOW} -out out.bin"
        ));
        assert!(said.to_lowercase().contains("successful"), "{said}");
        assert_eq!(bench.get("out.bin"), covered);

        let signed = crate::signed_data::check(
            &approval.contents,
            crate::signed_data::Content::Outside(&|hash| hash.of(&covered)),
        )
        .expect("a signature");
        let stamp = &tail.stamps[0];
        for (token, over) in [
            (signed.stamps[0].clone(), signed.value.clone()),
            (first_value(&stamp.token), around(&stamp.gap, stamp.end)),
        ] {
            bench.put("token.der", &token);
            bench.put("over.bin", &over);
            let said = bench.openssl(&format!(
                "ts -verify -token_in -in token.der -data over.bin -CAfile stamps.pem -attime {NOW}"
            ));
            assert!(said.contains("Verification: OK"), "{said}");
        }

        let mut answers = 0;
        for piece in tail
            .evidence
            .iter()
            .filter(|piece| piece.kind == Evidence::Ocsp)
        {
            bench.put("answer.der", piece.bytes);
            let said = bench.openssl("ocsp -respin answer.der -noverify -resp_text");
            if said.contains("Serial Number: 03") {
                let said = bench.openssl(&format!(
                    "ocsp -respin answer.der -issuer issuer.pem -cert signer.pem -CAfile root.pem -no_nonce -attime {NOW} -validity_period 999999999"
                ));
                assert!(said.contains("Response verify OK"), "{said}");
                assert!(said.contains("signer.pem: good"), "{said}");
                answers += 1;
            }
        }
        assert_eq!(answers, 1);
        bench.put(
            "list.der",
            &world.crl("http://crl.test/issuer").expect("a list"),
        );
        let said = bench.openssl("crl -inform DER -in list.der -CAfile issuer.pem -noout");
        assert!(said.contains("verify OK"), "{said}");
        println!("{scheme:?}: cms -verify -cades, ts -verify (2), ocsp and crl agree");
    }
}

/// Our world, with OpenSSL answering about the signer and stamping.
struct Mixed<'a> {
    world: &'a World,
    bench: &'a Bench,
}

impl Answers for Mixed<'_> {
    fn ocsp(&self, address: &str, question: &[u8]) -> Option<Vec<u8>> {
        self.bench.put("question.der", question);
        let said = self
            .bench
            .openssl("ocsp -reqin question.der -req_text -noverify");
        if !said.contains("Serial Number: 03") {
            return self.world.ocsp(address, question);
        }
        self.bench.openssl(
            "ocsp -index index.txt -CA issuer.pem -rsigner responder.pem -rkey responder.key -reqin question.der -respout answer.der -ndays 1",
        );
        Some(self.bench.get("answer.der"))
    }
    fn crl(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
}

impl Stamper for Mixed<'_> {
    fn stamp(&self, request: &[u8]) -> Option<Vec<u8>> {
        self.bench.put("request.tsq", request);
        self.bench.openssl(
            "ts -reply -config tsa.cnf -section tsa -queryfile request.tsq -signer stamper.pem -inkey stamper.key -out reply.tsr",
        );
        Some(self.bench.get("reply.tsr"))
    }
}

#[test]
#[ignore = "needs OpenSSL 3 or newer on the path"]
fn a_file_openssl_signed_answered_for_and_stamped_is_taken() {
    let bench = Bench::new("taken");
    // OpenSSL stamps by the clock on the wall.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs() as i64;
    let mut world = World::new(Scheme::P256);
    let answers = Draft::new(
        "Responder",
        4,
        vec![usage(SIGNS), purpose(false, &[ANSWERING])],
    );
    bench.holder(
        "responder",
        "-algorithm EC -pkeyopt ec_paramgen_curve:P-256",
        answers,
        &world.middle,
    );
    let stamps = Draft {
        to: NOW + 5 * YEAR,
        ..Draft::new(
            "Stamps",
            6,
            vec![usage(SIGNS), purpose(true, &[STAMPING]), asks_ocsp()],
        )
    };
    world.stamper = bench.holder(
        "stamper",
        "-algorithm RSA -pkeyopt rsa_keygen_bits:3072",
        stamps,
        &world.stamp_root,
    );
    bench.certificate("issuer", &world.middle.der);
    bench.put("index.txt", b"V\t290101000000Z\t\t03\tunknown\t/CN=Ada\n");
    bench.put("serial.txt", b"01\n");
    bench.put(
        "tsa.cnf",
        format!(
            "[tsa]\nserial = serial.txt\ndefault_policy = {POLICY}\ndigests = sha256\nsigner_digest = sha384\ness_cert_id_alg = sha256\naccuracy = secs:1\n"
        )
        .as_bytes(),
    );
    for (kind, how) in [
        (
            "-algorithm EC -pkeyopt ec_paramgen_curve:P-256",
            "-md sha256",
        ),
        (
            "-algorithm EC -pkeyopt ec_paramgen_curve:P-384",
            "-md sha512",
        ),
        ("-algorithm RSA -pkeyopt rsa_keygen_bits:2048", "-md sha512"),
        (
            "-algorithm RSA -pkeyopt rsa_keygen_bits:3072",
            "-md sha384 -keyopt rsa_padding_mode:pss -keyopt rsa_pss_saltlen:digest",
        ),
    ] {
        bench.holder("signer", kind, person("Ada", NAMED, 3), &world.middle);
        let file = world.load(|message| {
            bench.put("message.bin", message);
            bench.openssl(&format!(
                "cms -sign -cades -binary -in message.bin -signer signer.pem -inkey signer.key -certfile issuer.pem {how} -outform DER -out signature.der"
            ));
            bench.get("signature.der")
        });
        let mixed = Mixed {
            world: &world,
            bench: &bench,
        };
        world
            .about(&file, now, |loaded| check_loaded(loaded, &mixed))
            .expect("we accept its signature");
        let lasting = world
            .about(&file, now, |loaded| make_lasting(loaded, &mixed, &mixed))
            .expect("and its answer and stamp");
        let found = world
            .about(&lasting, now + 4 * YEAR, check_carried)
            .expect("four years later");
        assert_eq!(found.checked.national_id, NAMED);
        println!("{kind} {how}: signed, answered for and stamped by openssl, accepted here");
    }
}
