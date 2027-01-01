//! 컨테이너의 글자 콘솔. 지킴이가 pty를 쥐고 유닉스 소켓으로 나눠 준다. 붙는 쪽에는 지난 출력의 끝을 먼저 보낸다. 읽는 이가 없거나 느려도
//! 컨테이너를 막지 않는다.
//!
//! 내보내는 쪽은 글자 그대로다. 받는 쪽은 메시지의 열이다(수는 big-endian u16). 웹의 `terminalMessages.ts`와 같다.
//! - `0`, 길이, 글자: 입력
//! - `1`, 열, 줄: 화면 크기

use std::collections::VecDeque;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(target_os = "linux")]
use rustix::termios::Winsize;
#[cfg(target_os = "linux")]
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

/// 붙는 쪽에 먼저 보내는 지난 출력
const HISTORY: usize = 64 << 10;
/// 느린 쪽이 밀려도 되는 출력 조각 수. 넘으면 그쪽만 끊는다.
const BACKLOG: usize = 256;
/// 안에서 아직 읽지 않은 입력의 상한
const UNREAD: usize = 1 << 20;
/// 화면의 가장 큰 열과 줄
const MAX_SIZE: u16 = 1000;

/// 붙은 쪽이 보낸 것
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Keys(Vec<u8>),
    Size { cols: u16, rows: u16 },
}

impl Input {
    async fn read(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Self> {
        match from.read_u8().await? {
            0 => {
                let mut keys = vec![0; from.read_u16().await?.into()];
                from.read_exact(&mut keys).await?;
                Ok(Self::Keys(keys))
            }
            1 => {
                let (cols, rows) = (from.read_u16().await?, from.read_u16().await?);
                if [cols, rows].iter().all(|n| (1..=MAX_SIZE).contains(n)) {
                    Ok(Self::Size { cols, rows })
                } else {
                    Err(io::ErrorKind::InvalidData.into())
                }
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

/// 안에서 아직 읽지 않은 입력. 안에서 읽는 만큼만 들어가므로, 나머지를 여기 두고 출력을 계속 읽는다.
#[derive(Default)]
pub(crate) struct Typed(VecDeque<u8>);

impl Typed {
    /// 상한을 넘으면 새로 온 것을 버린다.
    pub fn add(&mut self, keys: &[u8]) {
        if self.0.len() + keys.len() <= UNREAD {
            self.0.extend(keys);
        }
    }

    /// 다음에 쓸 것
    pub fn next(&self) -> &[u8] {
        self.0.as_slices().0
    }

    /// [`Self::next`]를 쓴 결과. 쓰지 못하는 곳이면 버린다.
    pub fn wrote(&mut self, result: io::Result<usize>) {
        match result {
            Ok(n) => drop(self.0.drain(..n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => self.0.clear(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Console {
    shared: Arc<Mutex<Shared>>,
    input: mpsc::Sender<Input>,
}

struct Shared {
    history: VecDeque<u8>,
    output: broadcast::Sender<Vec<u8>>,
}

impl Console {
    /// `path`에서 듣기 시작한다. 받은 것은 돌려준 통로로 온다. 그것을 버리면 듣기와 붙은 연결이 끝난다.
    pub fn listen(path: &Path) -> io::Result<(Self, mpsc::Receiver<Input>)> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let (input, received) = mpsc::channel(BACKLOG);
        let console = Self {
            shared: Arc::new(Mutex::new(Shared {
                history: VecDeque::new(),
                output: broadcast::channel(BACKLOG).0,
            })),
            input,
        };
        let served = console.clone();
        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    accepted = listener.accept() => accepted,
                    () = served.input.closed() => return,
                };
                match accepted {
                    Ok((stream, _)) => {
                        tokio::spawn(served.clone().serve(stream));
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "cannot accept a console connection");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
        Ok((console, received))
    }

    /// 컨테이너가 낸 글자
    pub fn put(&self, bytes: &[u8]) {
        let mut shared = self.shared.lock().unwrap();
        shared.history.extend(bytes);
        let extra = shared.history.len().saturating_sub(HISTORY);
        shared.history.drain(..extra);
        let _ = shared.output.send(bytes.to_vec());
    }

    async fn serve(self, stream: UnixStream) {
        let (history, mut output) = {
            let shared = self.shared.lock().unwrap();
            let history: Vec<u8> = shared.history.iter().copied().collect();
            (history, shared.output.subscribe())
        };
        let (read, mut write) = stream.into_split();
        let send = async {
            if write.write_all(&history).await.is_err() {
                return;
            }
            // 밀리면(`Lagged`) 끊는다. 다시 붙으면 지난 출력부터 받는다.
            while let Ok(bytes) = output.recv().await {
                if write.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        };
        let receive = async {
            let mut read = BufReader::new(read);
            while let Ok(input) = Input::read(&mut read).await {
                if self.input.send(input).await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = send => {}
            () = receive => {}
            () = self.input.closed() => {}
        }
    }
}

#[cfg(target_os = "linux")]
/// 컨테이너가 도는 동안 pty `pty`와 콘솔을 잇는다. 끝나지 않는다(부르는 쪽이 버린다).
pub(super) async fn pump(
    pty: OwnedFd,
    console: &Console,
    input: &mut mpsc::Receiver<Input>,
    log: &mut impl io::Write,
) -> io::Result<()> {
    rustix::io::ioctl_fionbio(&pty, true)?;
    // SAFETY: `OwnedFd`는 버릴 때까지 같은 fd를 쥐고 있고, `AsyncFd`가 그 소유자다.
    let register = |pty| unsafe { AsyncFd::register(pty) }.map_err(io::Error::from);
    let mut pty = register(pty)?;
    let mut buf = [0u8; 4096];
    let mut typed = Typed::default();
    loop {
        let closed = tokio::select! {
            ready = pty.readable() => {
                let mut ready = ready?;
                let closed = ready.ready().is_read_closed();
                match ready.try_io(|p| Ok(rustix::io::read(p.as_fd(), &mut buf)?)) {
                    Ok(Ok(n @ 1..)) => {
                        console.put(&buf[..n]);
                        if let Err(e) = log.write_all(&buf[..n]) {
                            tracing::debug!(error = %e, "cannot write the console log");
                        }
                        false
                    }
                    Ok(_) => true,
                    Err(_would_block) => closed,
                }
            }
            ready = pty.writable(), if !typed.next().is_empty() => {
                let wrote = ready?.try_io(|p| Ok(rustix::io::write(p.as_fd(), typed.next())?));
                typed.wrote(wrote.unwrap_or_else(|_| Err(io::ErrorKind::WouldBlock.into())));
                false
            }
            Some(input) = input.recv() => {
                match input {
                    Input::Keys(keys) => typed.add(&keys),
                    Input::Size { cols, rows } => {
                        let size = Winsize { ws_col: cols, ws_row: rows, ws_xpixel: 0, ws_ypixel: 0 };
                        let _ = rustix::termios::tcsetwinsize(pty.as_fd(), size);
                    }
                }
                false
            }
        };
        if closed {
            // 안에서 콘솔을 연 프로그램이 잠시 없다(로그인 화면이 다시 뜨는 사이). tokio는 닫힘을 본 fd를 언제까지나
            // "읽을 수 있다"고 하므로, 다시 열린 뒤에 헛돌지 않게 새로 등록한다.
            tokio::time::sleep(Duration::from_millis(100)).await;
            pty = register(pty.into_inner())?;
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use std::io::Write as _;
    #[cfg(target_os = "linux")]
    use std::os::fd::AsRawFd;

    use super::*;

    async fn read(stream: &mut UnixStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0; n];
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut buf))
            .await
            .expect("console output")
            .unwrap();
        buf
    }

    #[tokio::test]
    async fn late_readers_get_the_end_of_the_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sock");
        let (console, mut input) = Console::listen(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        console.put(b"lost");
        console.put(&vec![b'.'; HISTORY - 5]);
        console.put(b"login");
        let mut a = UnixStream::connect(&path).await.unwrap();
        let history = read(&mut a, HISTORY).await;
        assert!(history.starts_with(b".") && history.ends_with(b"login"));
        a.write_all(b"\x00\x00\x05root\n").await.unwrap();
        assert_eq!(input.recv().await.unwrap(), Input::Keys(b"root\n".into()));
        console.put(b"more");
        assert_eq!(read(&mut a, 4).await, b"more");
    }

    /// 크기는 1~1000만 받는다. 넘거나 모르는 메시지를 보낸 쪽은 끊는다.
    #[tokio::test]
    async fn sizes_are_limited() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sock");
        let (_console, mut input) = Console::listen(&path).unwrap();
        let mut a = UnixStream::connect(&path).await.unwrap();
        a.write_all(b"\x01\x03\xe8\x00\x01").await.unwrap();
        let size = Input::Size {
            cols: 1000,
            rows: 1,
        };
        assert_eq!(input.recv().await.unwrap(), size);
        for bad in [
            &b"\x01\x03\xe9\x00\x01"[..],
            b"\x01\x00\x50\x03\xe9",
            b"\x01\x00\x00\x00\x18",
            b"\x02",
        ] {
            let mut a = UnixStream::connect(&path).await.unwrap();
            a.write_all(bad).await.unwrap();
            let closed = tokio::time::timeout(Duration::from_secs(5), a.read(&mut [0; 1])).await;
            // 읽지 않은 글자를 두고 끊으면 끝이 아니라 오류로 보인다.
            assert!(matches!(closed.unwrap(), Ok(0) | Err(_)), "{bad:?}");
        }
        assert!(input.try_recv().is_err());
    }

    /// 읽지 않는 이가 붙어 있어도 컨테이너와 다른 이는 막히지 않는다.
    #[tokio::test]
    async fn a_stuck_reader_blocks_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sock");
        let (console, _input) = Console::listen(&path).unwrap();
        let _stuck = UnixStream::connect(&path).await.unwrap();
        let mut reader = UnixStream::connect(&path).await.unwrap();
        console.put(b"0");
        assert_eq!(read(&mut reader, 1).await, b"0");
        for _ in 0..2000 {
            console.put(&[b'x'; 4096]);
            read(&mut reader, 4096).await;
        }
    }

    #[cfg(target_os = "linux")]
    /// 새 pty의 두 끝
    fn pty() -> (OwnedFd, std::fs::File) {
        use std::os::fd::FromRawFd;
        use std::ptr::{null, null_mut};
        let (mut master, mut slave) = (0, 0);
        // SAFETY: 두 fd를 받을 자리를 주고, 나머지는 기본값이다.
        assert_eq!(
            unsafe { libc::openpty(&mut master, &mut slave, null_mut(), null(), null()) },
            0
        );
        // SAFETY: 방금 받은, 나만 가진 fd다.
        unsafe {
            (
                OwnedFd::from_raw_fd(master),
                std::fs::File::from_raw_fd(slave),
            )
        }
    }

    #[cfg(target_os = "linux")]
    /// 안에서 늦게 읽어도 크게 붙여넣은 글이 잘리지 않고, 그동안 출력도 나온다.
    #[tokio::test]
    async fn a_large_paste_arrives_whole() {
        use std::io::Read as _;
        let (pty, mut slave) = pty();
        let mut raw = rustix::termios::tcgetattr(&slave).unwrap();
        raw.make_raw();
        rustix::termios::tcsetattr(&slave, rustix::termios::OptionalActions::Now, &raw).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (console, _) = Console::listen(&dir.path().join("c.sock")).unwrap();
        let (keys, mut input) = mpsc::channel(8);
        let text: Vec<u8> = (0..200_000u32).map(|i| b'a' + (i % 23) as u8).collect();
        for part in text.chunks(50_000) {
            keys.send(Input::Keys(part.to_vec())).await.unwrap();
        }
        let inside = std::thread::spawn(move || {
            slave.write_all(b"busy").unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let mut got = vec![0; 200_000];
            slave.read_exact(&mut got).unwrap();
            got
        });
        let mut log = Vec::new();
        let done = async {
            while !inside.is_finished() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let late = tokio::time::sleep(Duration::from_secs(10));
        tokio::select! {
            r = pump(pty, &console, &mut input, &mut log) => panic!("{r:?}"),
            () = done => {}
            () = late => panic!("the paste was cut"),
        }
        assert!(inside.join().unwrap() == text);
        assert_eq!(log, b"busy");
    }

    #[cfg(target_os = "linux")]
    /// 로그인 화면이 다시 뜨는 사이 안쪽이 잠깐 닫혀도 이어서 받고, 노는 동안 같은 스레드의 다른 일을 굶기지 않는다.
    #[test]
    fn the_terminal_may_close_and_open_again() {
        let (master, slave) = pty();
        let name = std::fs::read_link(format!("/proc/self/fd/{}", slave.as_raw_fd())).unwrap();
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let (console, mut input) = Console::listen(&dir.path().join("c.sock")).unwrap();
                let mut log = Vec::new();
                let inside = async {
                    let pause = || tokio::time::sleep(Duration::from_millis(300));
                    (&slave).write_all(b"one").unwrap();
                    pause().await;
                    drop(slave);
                    pause().await;
                    let slave = std::fs::File::options().write(true).open(name).unwrap();
                    pause().await;
                    (&slave).write_all(b"two").unwrap();
                    pause().await;
                };
                tokio::select! {
                    r = pump(master, &console, &mut input, &mut log) => panic!("{r:?}"),
                    () = inside => {}
                }
                done.send(log).unwrap();
            });
        });
        let log = result
            .recv_timeout(Duration::from_secs(10))
            .expect("the other work on the thread runs");
        assert_eq!(log, b"onetwo");
    }
}
