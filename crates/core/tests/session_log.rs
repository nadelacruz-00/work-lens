//! Rejected session commands are logged (spec 1257). A binary of its own:
//! the scoped log subscriber must not race other tests' threads.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;
use worklens_core::BoxFuture;
use worklens_core::capture::CaptureError;
use worklens_core::capture::envelope::FrameKey;
use worklens_core::capture::frames::{BatchSender, OutgoingBatch};
use worklens_core::capture::policy::{CaptureTarget, CapturedImage, Capturer};
use worklens_core::llm::{FakeLlmClient, RetryPolicy, SummariseReport};
use worklens_core::session::{
    CancelToken, Command, FrameKeySource, Pass2Deps, Phase, Session, SessionDeps, SessionError,
};
use worklens_core::store::Store;
use worklens_core::time::{DayRange, FakeClock, FakeTimer};

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

struct BufferWriter(Buffer);

impl Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buffer {
    type Writer = BufferWriter;
    fn make_writer(&'a self) -> BufferWriter {
        BufferWriter(self.clone())
    }
}

/// Never reached: nothing is recorded while idle.
struct Unused;

impl Capturer for Unused {
    fn capture(
        &self,
        _target: CaptureTarget,
    ) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
        Box::pin(async { Err(CaptureError::Capture("unused".into())) })
    }
}

impl BatchSender for Unused {
    fn send(&self, _batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport> {
        unreachable!("nothing is sent while idle")
    }
}

impl FrameKeySource for Unused {
    fn frame_key(&self) -> BoxFuture<'_, Option<FrameKey>> {
        Box::pin(async { None })
    }
}

#[tokio::test]
async fn rejected_commands_are_logged() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(buffer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let clock = FakeClock::new(1_800_000_000_000);
    let unused = Arc::new(Unused);
    let session = Session::open(
        Store::open_in_memory().unwrap(),
        SessionDeps::new(
            Arc::new(clock.clone()),
            Arc::new(FakeTimer::new(clock)),
            unused.clone(),
            unused.clone(),
            unused,
        ),
    )
    .unwrap();
    let day = DayRange::in_zone(
        chrono::NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
        &chrono::Utc,
    );
    let pass2 = Pass2Deps {
        client: Arc::new(FakeLlmClient::new()),
        retry: RetryPolicy::default(),
        model: "m".into(),
        fallback_models: Vec::new(),
        never_include: Vec::new(),
        day,
        cancel: CancelToken::new(),
        yesterday_override: None,
        sessions: None,
    };

    assert!(matches!(
        session.pause(None).await,
        Err(SessionError::InvalidTransition {
            from: Phase::Idle,
            command: Command::Pause
        })
    ));
    assert!(matches!(
        session.stop_and_summarize(pass2).await,
        Err(SessionError::InvalidTransition {
            from: Phase::Idle,
            command: Command::StopAndSummarize
        })
    ));

    let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("session command rejected")
            && text.contains("command=\"pause\"")
            && text.contains("command=\"stop_and_summarize\"")
            && text.contains("from=\"idle\""),
        "rejections are logged: {text}"
    );
}
