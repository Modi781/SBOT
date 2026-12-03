//! IMAP polling tests. Network access is never required: every test drives
//! [`EmailPoller`] through an in-memory [`MailboxSource`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sbot_channels::imap::{
    ENV_IMAP_ALLOWED_SENDERS, ENV_IMAP_DENIED_SENDERS, ENV_IMAP_HOST, ENV_IMAP_MAILBOX,
    ENV_IMAP_MARK_SEEN, ENV_IMAP_PASSWORD, ENV_IMAP_POLL_INTERVAL_SECS, ENV_IMAP_PORT,
    ENV_IMAP_READ_ONLY, ENV_IMAP_SELF_ADDRESSES, ENV_IMAP_SUBJECT_ALLOW, ENV_IMAP_SUBJECT_DENY,
    ENV_IMAP_USERNAME,
};
use sbot_channels::{
    ChannelError, EmailPoller, ImapConfig, InboundDecision, MailboxSource, RawMessage, RejectReason,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct MockSource {
    batches: Mutex<VecDeque<Vec<RawMessage>>>,
    seen_calls: Mutex<Vec<Vec<String>>>,
}

impl MockSource {
    fn with_batches(batches: Vec<Vec<RawMessage>>) -> Arc<Self> {
        Arc::new(Self {
            batches: Mutex::new(batches.into()),
            seen_calls: Mutex::new(Vec::new()),
        })
    }

    fn seen_calls(&self) -> Vec<Vec<String>> {
        self.seen_calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl MailboxSource for MockSource {
    async fn fetch_unseen(&self, limit: usize) -> Result<Vec<RawMessage>, ChannelError> {
        let mut batches = self.batches.lock().unwrap();
        let Some(mut batch) = batches.pop_front() else {
            return Ok(Vec::new());
        };
        batch.truncate(limit);
        Ok(batch)
    }

    async fn mark_seen(&self, ids: &[String]) -> Result<(), ChannelError> {
        self.seen_calls.lock().unwrap().push(ids.to_vec());
        Ok(())
    }
}

fn config() -> ImapConfig {
    let mut config = ImapConfig::new("imap.example.com", "bot@example.com", "top-secret");
    config.poll_interval = Duration::from_millis(10);
    config
}

fn raw(uid: &str, bytes: impl Into<Vec<u8>>) -> RawMessage {
    RawMessage {
        uid: uid.to_owned(),
        raw: bytes.into(),
    }
}

const TEXT_MESSAGE: &[u8] = b"From: Alice <alice@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: Re: Q3 budget\r\n\
Date: Thu, 3 Dec 2026 10:00:00 +0000\r\n\
Message-ID: <msg-2@example.com>\r\n\
In-Reply-To: <msg-1@example.com>\r\n\
References: <root@example.com> <msg-1@example.com>\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Thanks, looks good.\r\n\
--b\r\n\
Content-Type: text/csv; name=\"budget.csv\"\r\n\
Content-Disposition: attachment; filename=\"budget.csv\"\r\n\
\r\n\
a,b\r\n\
1,2\r\n\
--b--\r\n";

fn simple_message(message_id: &str) -> Vec<u8> {
    format!(
        "From: Alice <alice@example.com>\r\n\
         To: Bot <bot@example.com>\r\n\
         Subject: Ping\r\n\
         Date: Thu, 3 Dec 2026 10:00:00 +0000\r\n\
         Message-ID: <{message_id}>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         hello\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn parses_rfc822_into_source_event_and_marks_seen() {
    let source = MockSource::with_batches(vec![vec![raw("42", TEXT_MESSAGE)]]);
    let mut poller = EmailPoller::new(config(), source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.external_id, "msg-2@example.com");
    assert_eq!(event.thread_external_id, "root@example.com");
    assert_eq!(event.actor.as_deref(), Some("alice@example.com"));
    assert_eq!(event.text, "Thanks, looks good.");
    assert_eq!(event.metadata["source"], "imap");
    assert_eq!(event.metadata["subject"], "Re: Q3 budget");
    assert_eq!(event.metadata["from"], "Alice <alice@example.com>");
    assert_eq!(event.metadata["to"], "bot@example.com");
    assert_eq!(event.metadata["uid"], "42");
    assert_eq!(event.metadata["message_id"], "msg-2@example.com");
    assert_eq!(event.metadata["in_reply_to"], "msg-1@example.com");
    assert_eq!(
        event.metadata["references"],
        json!(["root@example.com", "msg-1@example.com"])
    );
    assert_eq!(event.received_at.to_rfc3339(), "2026-12-03T10:00:00+00:00");
    assert_eq!(event.attachments.len(), 1);
    assert_eq!(event.attachments[0].name, "budget.csv");
    assert_eq!(event.attachments[0].mime.as_deref(), Some("text/csv"));

    assert_eq!(source.seen_calls(), vec![vec!["42".to_owned()]]);
    assert!(poller.health().ok);
}

#[tokio::test]
async fn html_only_body_is_converted_to_plain_text() {
    let message = b"From: Carol <carol@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: HTML only\r\n\
Date: Thu, 3 Dec 2026 10:00:00 +0000\r\n\
Message-ID: <html@example.com>\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<html><body><p>Hello <b>world</b> &amp; friends</p></body></html>\r\n";
    let source = MockSource::with_batches(vec![vec![raw("7", message)]]);
    let mut poller = EmailPoller::new(config(), source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].text, "Hello world & friends");
    assert!(!events[0].text.contains('<'));
}

#[tokio::test]
async fn filters_self_and_disallowed_senders_and_deduplicates() {
    let self_message = b"From: Bot <bot@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: to myself\r\n\
Message-ID: <self@example.com>\r\n\
\r\n\
ignore me\r\n";
    let disallowed = b"From: Eve <eve@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: spam\r\n\
Message-ID: <eve@example.com>\r\n\
\r\n\
buy this\r\n";
    let empty_body = b"From: Alice <alice@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: no body\r\n\
Message-ID: <empty@example.com>\r\n\
\r\n";
    // A sender allowlist must reject messages that have no parseable From.
    let no_from = b"Subject: no sender\r\n\
Message-ID: <nofrom@example.com>\r\n\
\r\n\
hello\r\n";

    let mut config = config();
    config.self_addresses = vec!["bot@example.com".to_owned()];
    config.allowed_senders = vec!["Alice <alice@example.com>".to_owned()];

    let batch = vec![
        raw("7", self_message),
        raw("8", disallowed),
        raw("9", empty_body),
        raw("10", simple_message("dup@example.com")),
        raw("11", simple_message("dup@example.com")),
        raw("13", no_from),
    ];
    let source = MockSource::with_batches(vec![batch.clone(), batch]);
    let mut poller = EmailPoller::new(config, source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].external_id, "dup@example.com");
    assert_eq!(
        source.seen_calls()[0],
        vec![
            "10".to_owned(),
            "11".to_owned(),
            "13".to_owned(),
            "7".to_owned(),
            "8".to_owned(),
            "9".to_owned()
        ]
    );

    // Same batch again: both UID and message-id dedupe suppress duplicates,
    // but the UIDs are still acknowledged so the server can advance.
    let events = poller.poll_once().await.unwrap();
    assert!(events.is_empty());
    assert_eq!(source.seen_calls().len(), 2);
}

#[tokio::test]
async fn thread_falls_back_to_in_reply_to_then_subject_hash() {
    let reply = b"From: Alice <alice@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: Re: plan\r\n\
Date: Thu, 3 Dec 2026 10:00:00 +0000\r\n\
Message-ID: <reply@example.com>\r\n\
In-Reply-To: <parent@example.com>\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
reply body\r\n";
    let no_ids = b"From: Alice <alice@example.com>\r\n\
To: Bot <bot@example.com>\r\n\
Subject: Only a subject\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
anonymous body\r\n";
    let source = MockSource::with_batches(vec![vec![raw("20", reply), raw("21", no_ids)]]);
    let mut poller = EmailPoller::new(config(), source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].external_id, "reply@example.com");
    assert_eq!(events[0].thread_external_id, "parent@example.com");
    assert_eq!(events[1].external_id, "imap:21");
    assert!(events[1].thread_external_id.starts_with("subject-"));
    assert_eq!(events[1].thread_external_id.len(), "subject-".len() + 16);
}

#[tokio::test]
async fn malformed_and_empty_messages_are_skipped_without_panicking() {
    let source = MockSource::with_batches(vec![vec![
        raw("1", Vec::new()),
        raw(
            "2",
            b"Subject: no body\r\nFrom: alice@example.com\r\n\r\n".to_vec(),
        ),
    ]]);
    let mut poller = EmailPoller::new(config(), source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert!(events.is_empty());
    assert_eq!(
        source.seen_calls(),
        vec![vec!["1".to_owned(), "2".to_owned()]]
    );
    assert!(poller.health().ok);
}

#[tokio::test]
async fn marks_seen_only_when_configured() {
    let source = MockSource::with_batches(vec![vec![raw("5", simple_message("m5@example.com"))]]);
    let mut config = config();
    config.mark_seen = false;
    let mut poller = EmailPoller::new(config, source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    assert!(source.seen_calls().is_empty());
}

fn message_from(from: &str, subject: &str, body: &str, id: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\n\
         To: Bot <bot@example.com>\r\n\
         Subject: {subject}\r\n\
         Date: Thu, 3 Dec 2026 10:00:00 +0000\r\n\
         Message-ID: <{id}>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         {body}\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn denied_senders_take_precedence_over_allowlist() {
    let mut config = config();
    config.allowed_senders = vec!["alice@example.com".to_owned()];
    config.denied_senders = vec!["Alice <alice@example.com>".to_owned()];
    let source = MockSource::with_batches(vec![vec![raw(
        "1",
        message_from(
            "Alice <alice@example.com>",
            "Q3 budget",
            "hello",
            "denied@example.com",
        ),
    )]]);
    let mut poller = EmailPoller::new(config, source.clone()).unwrap();

    assert!(poller.poll_once().await.unwrap().is_empty());
    assert_eq!(source.seen_calls(), vec![vec!["1".to_owned()]]);
}

#[tokio::test]
async fn subject_allow_and_deny_rules_filter_messages() {
    let mut config = config();
    config.subject_allow_contains = vec!["budget".to_owned()];
    config.subject_deny_contains = vec!["spam".to_owned()];
    let source = MockSource::with_batches(vec![vec![
        raw(
            "1",
            message_from(
                "Alice <alice@example.com>",
                "Q3 BUDGET",
                "ok",
                "ok@example.com",
            ),
        ),
        raw(
            "2",
            message_from(
                "Alice <alice@example.com>",
                "lunch",
                "no match",
                "no@example.com",
            ),
        ),
        raw(
            "3",
            message_from(
                "Alice <alice@example.com>",
                "budget spam",
                "denied",
                "spam@example.com",
            ),
        ),
        raw(
            "4",
            message_from(
                "Alice <alice@example.com>",
                "budget",
                "   ",
                "empty@example.com",
            ),
        ),
    ]]);
    let mut poller = EmailPoller::new(config, source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].external_id, "ok@example.com");
    assert_eq!(
        source.seen_calls(),
        vec![vec![
            "1".to_owned(),
            "2".to_owned(),
            "3".to_owned(),
            "4".to_owned()
        ]]
    );
}

#[tokio::test]
async fn read_only_mode_never_marks_seen() {
    let mut config = config();
    config.read_only = true;
    assert!(config.mark_seen);
    assert!(!config.effective_mark_seen());
    assert!(format!("{config:?}").contains("read_only: true"));

    let source = MockSource::with_batches(vec![vec![raw(
        "9",
        message_from(
            "Alice <alice@example.com>",
            "Ping",
            "hello",
            "ro@example.com",
        ),
    )]]);
    let mut poller = EmailPoller::new(config, source.clone()).unwrap();

    let events = poller.poll_once().await.unwrap();
    assert_eq!(events.len(), 1);
    assert!(source.seen_calls().is_empty());
}

#[tokio::test]
async fn config_decisions_report_reasons_for_filtered_messages() {
    let mut config = config();
    config.self_addresses = vec!["bot@example.com".to_owned()];
    assert_eq!(
        config.accept_message(Some("bot@example.com"), "hi", "body"),
        InboundDecision::Reject(RejectReason::SelfSender)
    );
    assert_eq!(
        config.accept_message(Some("alice@example.com"), "hi", "body"),
        InboundDecision::Accept
    );

    let empty = raw("1", Vec::new());
    assert_eq!(
        config.evaluate_message(&empty),
        InboundDecision::Reject(RejectReason::ParseFailure)
    );
    assert_eq!(RejectReason::ParseFailure.as_str(), "parse_failure");
}

#[tokio::test]
async fn run_processes_two_polls_then_cancels() {
    let source = MockSource::with_batches(vec![
        vec![raw("1", simple_message("first@example.com"))],
        vec![raw("2", simple_message("second@example.com"))],
    ]);
    let poller = EmailPoller::new(config(), source.clone()).unwrap();
    let cancel = CancellationToken::new();
    let delivered = Arc::new(Mutex::new(Vec::new()));

    let callback_delivered = delivered.clone();
    let callback_cancel = cancel.clone();
    let handle = tokio::spawn(async move {
        poller
            .run(cancel, move |event| {
                let delivered = callback_delivered.clone();
                let cancel = callback_cancel.clone();
                async move {
                    delivered.lock().unwrap().push(event.external_id);
                    if delivered.lock().unwrap().len() >= 2 {
                        cancel.cancel();
                    }
                    Ok(())
                }
            })
            .await
    });

    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("run loop did not stop after cancellation")
        .expect("run task panicked");
    assert!(result.is_ok());
    assert_eq!(
        *delivered.lock().unwrap(),
        vec![
            "first@example.com".to_owned(),
            "second@example.com".to_owned()
        ]
    );
}

#[test]
fn config_from_env_reads_values_and_never_echoes_password() {
    let vars = [
        ENV_IMAP_HOST,
        ENV_IMAP_PORT,
        ENV_IMAP_USERNAME,
        ENV_IMAP_PASSWORD,
        ENV_IMAP_MAILBOX,
        ENV_IMAP_POLL_INTERVAL_SECS,
        ENV_IMAP_ALLOWED_SENDERS,
        ENV_IMAP_DENIED_SENDERS,
        ENV_IMAP_SELF_ADDRESSES,
        ENV_IMAP_SUBJECT_ALLOW,
        ENV_IMAP_SUBJECT_DENY,
        ENV_IMAP_MARK_SEEN,
        ENV_IMAP_READ_ONLY,
    ];
    for var in vars {
        // SAFETY: this is the only test in this binary that touches these
        // variables, and it holds no references to the environment.
        unsafe { std::env::remove_var(var) };
    }
    // SAFETY: see above.
    unsafe {
        std::env::set_var(ENV_IMAP_HOST, "imap.example.com");
        std::env::set_var(ENV_IMAP_PORT, "1993");
        std::env::set_var(ENV_IMAP_USERNAME, "bot@example.com");
        std::env::set_var(ENV_IMAP_PASSWORD, "top-secret");
        std::env::set_var(ENV_IMAP_MAILBOX, "Bots");
        std::env::set_var(ENV_IMAP_POLL_INTERVAL_SECS, "5");
        std::env::set_var(
            ENV_IMAP_ALLOWED_SENDERS,
            "alice@example.com, bob@example.com",
        );
        std::env::set_var(ENV_IMAP_SELF_ADDRESSES, "bot@example.com");
        std::env::set_var(
            ENV_IMAP_DENIED_SENDERS,
            "eve@example.com, mallory@example.com",
        );
        std::env::set_var(ENV_IMAP_SUBJECT_ALLOW, "budget, invoice");
        std::env::set_var(ENV_IMAP_SUBJECT_DENY, "spam");
        std::env::set_var(ENV_IMAP_MARK_SEEN, "false");
        std::env::set_var(ENV_IMAP_READ_ONLY, "1");
    }

    let config = ImapConfig::from_env().unwrap();
    assert_eq!(config.host, "imap.example.com");
    assert_eq!(config.port, 1993);
    assert_eq!(config.mailbox, "Bots");
    assert_eq!(config.poll_interval, Duration::from_secs(5));
    assert_eq!(
        config.allowed_senders,
        vec!["alice@example.com", "bob@example.com"]
    );
    assert_eq!(config.self_addresses, vec!["bot@example.com"]);
    assert_eq!(
        config.denied_senders,
        vec!["eve@example.com", "mallory@example.com"]
    );
    assert_eq!(config.subject_allow_contains, vec!["budget", "invoice"]);
    assert_eq!(config.subject_deny_contains, vec!["spam"]);
    assert!(!config.mark_seen);
    assert!(config.read_only);
    assert!(!config.effective_mark_seen());
    assert!(config.use_tls);
    let debug = format!("{config:?}");
    assert!(!debug.contains("top-secret"));
    assert!(debug.contains("<redacted>"));
    assert!(debug.contains("read_only: true"));

    // SAFETY: see above.
    unsafe { std::env::remove_var(ENV_IMAP_HOST) };
    let error = ImapConfig::from_env().unwrap_err();
    let message = error.to_string();
    assert!(message.contains(ENV_IMAP_HOST));
    assert!(!message.contains("top-secret"));

    // SAFETY: see above.
    unsafe {
        std::env::set_var(ENV_IMAP_HOST, "imap.example.com");
        std::env::set_var(ENV_IMAP_READ_ONLY, "maybe");
    }
    let error = ImapConfig::from_env().unwrap_err();
    assert!(error.to_string().contains(ENV_IMAP_READ_ONLY));

    for var in vars {
        // SAFETY: see above.
        unsafe { std::env::remove_var(var) };
    }
}
