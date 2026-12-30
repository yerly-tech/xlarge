//! The web client's reactive reads that must update, run under Node.

use std::process::Command;

use xlarge_platform::test_support::deadline;

fn run_web(script: &str) {
    run_web_with_args(script, &[]);
}

fn run_web_with_args(script: &str, args: &[String]) {
    let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web");
    let run = Command::new("node")
        .args(["--conditions=browser", "--experimental-strip-types", script])
        .args(args)
        .current_dir(&web)
        .output()
        .expect("node runs the web test");
    assert!(
        run.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn a_label_that_arrives_after_the_words_replaces_the_raw_code() {
    run_web("tests/labeled-words.mjs");
}

#[test]
fn a_second_press_while_a_write_is_in_flight_does_not_start_a_second_write() {
    run_web("tests/flight.mjs");
}

#[test]
fn a_company_switch_that_throws_puts_the_select_back() {
    run_web("tests/company-choice.mjs");
}

#[test]
fn the_bell_asks_for_a_new_ticket_when_the_stream_dies() {
    run_web("tests/bell.mjs");
}

#[test]
fn two_sales_queued_at_once_both_stay() {
    run_web("tests/pos-enqueue.mjs");
}

#[test]
fn a_write_whose_body_is_not_json_is_shell_failed() {
    run_web("tests/answer-body.mjs");
}

#[test]
fn a_fetch_that_never_returns_is_aborted_after_the_named_wait() {
    run_web_with_args(
        "tests/request-wait.mjs",
        &[deadline(400).as_millis().to_string()],
    );
}

#[test]
fn a_charts_money_caption_stays_the_kurus_string() {
    run_web("tests/chart-money.mjs");
}

#[test]
fn a_list_with_a_parent_nests_what_it_already_holds_and_a_collapse_hides_the_children() {
    run_web("tests/hierarchy.mjs");
}

#[test]
fn a_write_keeps_one_key_until_the_server_has_answered_it() {
    run_web("tests/write-key.mjs");
}

#[test]
fn assistant_steps_are_reviewed_and_sent_once() {
    run_web("tests/assistant-step.mjs");
}

#[test]
fn a_write_uses_the_outcome_the_door_reports() {
    run_web("tests/outcome.mjs");
}

#[test]
fn a_typed_number_is_read_in_the_language_it_was_typed_in() {
    run_web("tests/number-input.mjs");
}

#[test]
fn an_older_till_cannot_reuse_a_newer_sale() {
    run_web("tests/older-till.mjs");
}

#[test]
fn pending_answers_follow_the_view_that_asked() {
    run_web_with_args(
        "--conditions=development",
        &["tests/async-views.mjs".into()],
    );
}
