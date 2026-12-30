//! 로그 줄의 꼴. 저널로 갈 때는 줄 앞에 sd-daemon 등급(`<3>` 오류, `<4>` 경고 …)을 붙인다 — systemd가 떼어 내 journald
//! `PRIORITY`로 적는다. 없으면 모든 줄이 "정보"로 남아, 오류만 거르는 노드 로그·진단·`journalctl -p err`에 하나도 나오지 않는다.

use std::fmt;
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::{Format, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

#[derive(Default)]
pub struct LogFormat {
    line: Format,
    /// 저널로 간다(등급을 붙인다)
    journal: bool,
}

impl LogFormat {
    pub fn for_stdout() -> Self {
        Self {
            journal: stdout_is_journal(),
            ..Default::default()
        }
    }
}

/// stdout이 저널로 이어졌는지: systemd가 `JOURNAL_STREAM`에 적은 `장치:inode`가 stdout의 것과 같다. 변수만 보면 출력을 파일이나
/// 파이프로 돌린 자식에게도 등급이 붙는다.
fn stdout_is_journal() -> bool {
    let Ok(stream) = std::env::var("JOURNAL_STREAM") else {
        return false;
    };
    std::io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| File::from(fd).metadata())
        .is_ok_and(|m| stream == format!("{}:{}", m.dev(), m.ino()))
}

fn priority(level: Level) -> u8 {
    match level {
        Level::ERROR => 3,
        Level::WARN => 4,
        Level::INFO => 6,
        _ => 7,
    }
}

impl<S, N> FormatEvent<S, N> for LogFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        if self.journal {
            write!(writer, "<{}>", priority(*event.metadata().level()))?;
        }
        self.line.format_event(ctx, writer, event)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn lines(journal: bool) -> Vec<String> {
        let out = Buffer::default();
        let writer = out.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(Level::DEBUG)
            .with_ansi(false)
            .event_format(LogFormat {
                journal,
                ..Default::default()
            })
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!(disk = "full", "cannot write");
            tracing::warn!("slow");
            tracing::info!("ready");
            tracing::debug!("detail");
        });
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn journal_lines_start_with_their_priority() {
        let lines = lines(true);
        for (line, prefix) in lines.iter().zip(["<3>", "<4>", "<6>", "<7>"]) {
            assert!(line.starts_with(prefix), "{line}");
        }
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("ERROR"), "{}", lines[0]);
        assert!(
            lines[0].ends_with("cannot write disk=\"full\""),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn other_outputs_have_no_priority() {
        for line in lines(false) {
            assert!(!line.starts_with('<'), "{line}");
        }
    }
}
