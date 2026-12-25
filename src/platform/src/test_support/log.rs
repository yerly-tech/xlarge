//! The one way a test reads the log.
//!
//! Whether a log line is wanted is decided once per line of source, for every
//! thread, and kept. While only one subscriber lives in the process, tracing
//! asks the thread that reaches the line first, and a test's subscriber
//! belongs to its own thread: another test that reached the line first, with
//! nobody listening, switched it off for the test that was. Rebuilding the
//! kept answers before the read does not help, because the other test can
//! arrive just after.
//!
//! So two subscribers that want nothing live as long as the process. With
//! more than one, tracing asks them all, and their answer is "ask again each
//! time": the line is then put to the subscriber of the thread that writes it.
//! A thread with none stays quiet.
//!
//! The two are there from the first read in the process on. A line another
//! thread is reaching for the first time at that very moment can still be
//! decided the old way; the next read in the process opens it again.

use std::sync::{Arc, Mutex, OnceLock};

use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, Interest};
use tracing::{Dispatch, Event, Level, Metadata, Subscriber};

/// Wants no line, and lets no line be switched off for good.
struct AskEachTime;

impl Subscriber for AskEachTime {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }

    fn enabled(&self, _: &Metadata<'_>) -> bool {
        false
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, _: &Event<'_>) {}

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn keep_every_line_open() {
    static OPEN: OnceLock<[Dispatch; 2]> = OnceLock::new();
    OPEN.get_or_init(|| [Dispatch::new(AskEachTime), Dispatch::new(AskEachTime)]);
}

/// Listen with `subscriber` on this thread until the guard is dropped.
#[must_use = "the listening ends when the guard is dropped"]
pub fn listen(subscriber: impl Subscriber + Send + Sync + 'static) -> DefaultGuard {
    keep_every_line_open();
    tracing::subscriber::set_default(subscriber)
}

/// Listen with `subscriber` on every thread that has none of its own, for as
/// long as the process lives. For work that moves between threads. The first
/// one stays: an error says that something in this process already listens.
pub fn listen_everywhere(
    subscriber: impl Subscriber + Send + Sync + 'static,
) -> Result<(), tracing::subscriber::SetGlobalDefaultError> {
    keep_every_line_open();
    tracing::subscriber::set_global_default(subscriber)
}

/// What this thread logs from now on, as the server would print it.
pub fn read(level: Level) -> Reading {
    let written = Written::default();
    let writer = written.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    Reading {
        written,
        _listening: listen(subscriber),
    }
}

/// The log of one thread; it is read until this is dropped.
pub struct Reading {
    written: Written,
    _listening: DefaultGuard,
}

impl Reading {
    pub fn text(&self) -> String {
        self.written.text()
    }
}

/// A place to write lines and read them back.
#[derive(Clone, Default)]
pub struct Written(Arc<Mutex<Vec<u8>>>);

impl Written {
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("the log").clone()).expect("text")
    }
}

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("the log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_line() {
        tracing::debug!("a line another test reaches first");
    }

    /// Another test reaches the line while this one is already listening, and
    /// before it writes the line itself.
    #[test]
    fn a_line_another_thread_reached_first_is_still_read() {
        let log = read(Level::DEBUG);
        std::thread::spawn(a_line).join().expect("the other test");
        assert_eq!(log.text(), "", "only this thread is read");
        a_line();
        assert!(log.text().contains("a line another test reaches first"));
    }

    /// A test that listens its own way can miss a line, and one that says a
    /// secret is in no line then passes without having read it.
    #[test]
    fn every_test_reads_the_log_this_way() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        let mut folders = vec![source];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).expect("a folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    if !path.ends_with("node_modules") {
                        folders.push(path);
                    }
                } else if path.extension().is_some_and(|end| end == "rs")
                    && !path.ends_with("test_support/log.rs")
                {
                    let text = std::fs::read_to_string(&path).expect("a source file");
                    for own in [
                        "subscriber::set_default(",
                        "subscriber::with_default(",
                        "dispatcher::set_default(",
                        "dispatcher::with_default(",
                        "set_global_default(",
                        "rebuild_interest_cache(",
                    ] {
                        if text.contains(own) {
                            found.push(format!("{}: {own}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "read the log with `test_support::log`: {found:#?}"
        );
    }
}
