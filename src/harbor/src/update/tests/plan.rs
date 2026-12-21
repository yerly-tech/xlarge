mod tests {
    use super::super::*;

    /// The fixture the faces' tests check is what this key signs today.
    #[test]
    fn the_pinned_signed_manifest_is_what_the_test_key_signs() {
        let text =
            serde_json::to_string_pretty(&manifest("0.1.0", ['a', 'b', 'c'])).expect("json") + "\n";
        assert_eq!(text, crate::fake::SIGNED_MANIFEST);
        let (key, signature) = sign(text.as_bytes());
        assert_eq!(key, crate::fake::SIGNED_MANIFEST_KEY);
        assert_eq!(signature, crate::fake::SIGNED_MANIFEST_SIG);
    }

    #[test]
    fn update_check_reads_the_signature_and_writes_nothing() {
        let (request, _, folder) = prepared("check", false);
        let compose = folder.join("install").join("compose.yml");
        let before = std::fs::read(&compose).expect("compose");
        let note = check_only(&request, &FakeSystem::default()).expect("checked");
        assert_eq!(note.from, "0.1.0");
        assert_eq!(note.to, "0.2.0");
        assert!(note.ready);
        assert_eq!(std::fs::read(&compose).expect("compose"), before);
        assert!(!folder.join("backups").exists());
        let (bad, _, _) = prepared("check-bad", true);
        assert!(check_only(&bad, &FakeSystem::default()).is_err());
    }

    #[test]
    fn a_signature_that_does_not_match_is_refused_before_anything_is_pulled() {
        let (request, _key, folder) = prepared("tampered", true);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let error = UpdatePlan::new(&request, &system).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)), "{error:?}");
        assert_eq!(docker.pulls.get(), 0);
        assert!(
            !folder.join("backups").exists(),
            "nothing was backed up either"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_release_with_no_signature_beside_it_is_refused() {
        let (request, _key, folder) = prepared("lonely", false);
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        std::fs::remove_file(format!("{}.sig", path.display())).expect("remove the signature");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)), "{error:?}");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_build_with_no_key_refuses_every_release() {
        let (mut request, _key, folder) = prepared("nokey", false);
        request.keys = ReleaseKeys::default();
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)));
        // One side's keys alone is a build that cannot check a release either.
        request.keys = crate::fake::release_keys();
        request.keys.mldsa.clear();
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(
            error.to_string().contains("carries no release key"),
            "{error}"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_version_it_already_runs_is_not_an_update() {
        let (request, _key, folder) = prepared("same", false);
        // Sign the release the stack already runs, and say it is the new one.
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        let text = serde_json::to_string_pretty(&installed).expect("json") + "\n";
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        std::fs::write(path, &text).expect("manifest");
        sign_beside(path, text.as_bytes());
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("nothing to do");
        assert!(matches!(error, Error::Plan(_)));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_compose_file_of_another_install_is_refused() {
        let (request, _key, folder) = prepared("other", false);
        std::fs::write(
            folder.join("install").join("compose.yml"),
            "name: something-else\n",
        )
        .expect("compose.yml");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Plan(_)));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn an_address_is_read_with_curl_and_its_signature_from_the_same_address() {
        let (request, _key, folder) = prepared("url", false);
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        let text = std::fs::read_to_string(path).expect("manifest");
        let signature =
            std::fs::read_to_string(format!("{}.sig", path.display())).expect("signature");
        let source = ReleaseSource::Url("https://releases.example.com/release.json".into());
        let system = FakeSystem {
            program_answer: Ok(text),
            ..FakeSystem::default()
        };
        let (read, _) = source.read(&system).expect("fetched");
        assert!(read.contains("0.2.0"));
        let runs = system.runs.borrow();
        assert_eq!(runs[0].0, "curl");
        assert_eq!(
            runs[0].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json")
        );
        // The signatures are asked for at the same address, `.sig` and
        // `.mldsa` after it.
        assert_eq!(
            runs[1].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json.sig")
        );
        assert_eq!(
            runs[2].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json.mldsa")
        );
        assert!(!signature.is_empty());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_source_is_a_file_or_an_address_as_a_person_writes_it() {
        assert_eq!(
            ReleaseSource::parse("https://example.com/r.json"),
            ReleaseSource::Url("https://example.com/r.json".into())
        );
        assert_eq!(
            ReleaseSource::parse("/tmp/release.json"),
            ReleaseSource::File(PathBuf::from("/tmp/release.json"))
        );
        assert_eq!(
            ReleaseSource::Url("https://example.com/r.json".into()).describe(),
            "https://example.com/r.json"
        );
    }

    #[test]
    fn a_compose_file_that_does_not_open_the_3x_store_is_not_moved_by_guess() {
        let (request, _key, folder) = prepared_with("move-unknown", false, Some("4.1.2"));
        let compose = folder.join("install").join("compose.yml");
        let text = std::fs::read_to_string(&compose).expect("compose");
        std::fs::write(&compose, text.replace("xlarge.db", "elsewhere.db")).expect("write");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(error.to_string().contains("not moved by guess"), "{error}");
        std::fs::remove_dir_all(&folder).ok();
    }
}
