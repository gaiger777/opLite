//! USB 중계(계획 187 §2): 장치 하나의 `usbredirect` 연결을 붙든 채 QEMU 쪽 연결만 바꾼다. `orbivisord usb-relay`가 장치가 꽂힌
//! 노드에서 돌린다.
//!
//! 데몬이 제어 소켓으로 명령 한 줄(JSON)을 보내고 답 한 줄을 받는다([`ask`]). QEMU 쪽 연결은 데몬이 만든 socketpair의 한쪽을
//! 명령과 함께 넘긴다(SCM_RIGHTS). 그래서 가둔 QEMU가 중계의 소켓에 붙을 일이 없다.
//!
//! 실시간 마이그레이션(§2.2): 대상의 연결을 `attach {next}`로 먼저 걸고, 원본이 멈추면 `hold`로 장치 → 원본을 멈춘 뒤 원본이 다
//! 읽기를 기다린다. 원본이 닫으면 대상으로 바꾼다. 멈추지 않은 채 원본이 닫히면 세션을 끝내고 다음 연결에서 장치를 새로 연다.

use std::io::{self, IoSlice, IoSliceMut};
use std::net::SocketAddr;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt, Interest};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// `hold`의 상한: 넘으면 다시 흘린다(장치가 게스트에서 한 번 다시 붙을 수 있다).
pub const HOLD_MAX: Duration = Duration::from_secs(10);
/// `usbredirect`가 뜰 때까지
const OPEN_MAX: Duration = Duration::from_secs(5);
/// 제어 명령 한 줄을 주고받는 상한
const ASK_MAX: Duration = Duration::from_secs(15);
const MAX_LINE: usize = 4096;
const CHUNK: usize = 64 * 1024;

/// 제어 명령
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// 함께 넘긴 연결을 붙인다. `next`면 지금 연결이 닫힐 때까지 기다리게 두고, 아니면 지금 세션을 끝내고 장치를 새로 연다.
    /// `owner`는 `Status`가 그대로 돌려준다(데몬이 다시 떠도 누구의 연결인지 안다).
    Attach {
        next: bool,
        owner: String,
    },
    /// 장치 → 지금 연결을 멈추고, 넘긴 것을 상대가 다 읽으면 답한다.
    Hold,
    /// 멈춤을 푼다.
    Release,
    Status,
}

/// 제어 명령의 답
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// 없으면 됐다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 붙은 연결의 주인. 없으면 붙은 연결이 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// 기다리는 연결이 있다.
    pub next: bool,
    /// 지금 연결에 넘긴 바이트. 연결이 다른 노드를 지나면 그쪽이 QEMU에 이만큼 넘겼는지 본다.
    pub sent: u64,
}

/// 중계 설정
pub struct Relay {
    /// 장치를 여는 명령(`usbredirect --device … --as {address}`)
    pub command: Vec<String>,
    /// 그 명령이 듣는 주소(중계의 비공개 네트워크 이름공간의 루프백)
    pub address: SocketAddr,
    pub control: PathBuf,
}

type Asked = (Request, Option<UnixStream>, oneshot::Sender<Reply>);

impl Relay {
    /// 장치가 사라질 때까지 돈다.
    pub async fn run(self) -> io::Result<()> {
        let listener = UnixListener::bind(&self.control)?;
        let (tx, mut requests) = mpsc::channel::<Asked>(4);
        let server = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((s, _)) => drop(tokio::spawn(serve(s, tx.clone()))),
                    Err(_) => sleep(Duration::from_millis(100)).await,
                }
            }
        });
        let mut client: Option<Client> = None;
        let done = loop {
            let client_now = match client.take() {
                Some(c) => c,
                None => wait_client(&mut requests).await,
            };
            let (device, child) = match self.open().await {
                Ok(d) => d,
                Err(e) => break Err(e),
            };
            let end = Session::new(device, client_now).run(&mut requests).await;
            stop(child).await;
            match end {
                End::Device => break Ok(()),
                End::Client => {}
                End::Replaced(c) => client = Some(c),
            }
        };
        server.abort();
        let _ = std::fs::remove_file(&self.control);
        done
    }

    async fn open(&self) -> io::Result<(TcpStream, Child)> {
        let mut child = tokio::process::Command::new(&self.command[0])
            .args(&self.command[1..])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let until = Instant::now() + OPEN_MAX;
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(io::Error::other(format!(
                    "cannot open the USB device ({status})"
                )));
            }
            match TcpStream::connect(self.address).await {
                Ok(s) => {
                    s.set_nodelay(true)?;
                    return Ok((s, child));
                }
                Err(e) if Instant::now() >= until => return Err(e),
                Err(_) => sleep(Duration::from_millis(20)).await,
            }
        }
    }
}

/// 장치를 놓게 하고 거둔다. `usbredirect`는 SIGTERM을 받으면 노드의 드라이버를 되돌린다.
async fn stop(mut child: Child) {
    if let Some(pid) = child
        .id()
        .and_then(|p| rustix::process::Pid::from_raw(p as i32))
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
    if timeout(Duration::from_secs(3), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

/// 붙은 연결이 없을 때: 첫 `attach`를 기다린다.
async fn wait_client(requests: &mut mpsc::Receiver<Asked>) -> Client {
    loop {
        let Some((request, stream, reply)) = requests.recv().await else {
            return std::future::pending().await;
        };
        let (answer, client) = match (request, stream) {
            (Request::Attach { next: false, owner }, Some(s)) => {
                let client = Client::new(s, owner);
                (client.reply(false), Some(client))
            }
            (Request::Status, _) => (Reply::default(), None),
            _ => (failed("no VM is attached to the USB device"), None),
        };
        let _ = reply.send(answer);
        if let Some(c) = client {
            return c;
        }
    }
}

fn failed(why: &str) -> Reply {
    Reply {
        error: Some(why.into()),
        ..Reply::default()
    }
}

/// 한쪽 방향의 아직 넘기지 않은 바이트
struct Pipe {
    data: Box<[u8]>,
    start: usize,
    end: usize,
}

impl Pipe {
    fn new() -> Self {
        Self {
            data: vec![0; CHUNK].into(),
            start: 0,
            end: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// 비었을 때만 부른다.
    async fn fill(&mut self, from: &mut (impl AsyncReadExt + Unpin)) -> io::Result<usize> {
        let n = from.read(&mut self.data).await?;
        (self.start, self.end) = (0, n);
        Ok(n)
    }

    async fn drain(&mut self, to: &mut (impl AsyncWriteExt + Unpin)) -> io::Result<usize> {
        let n = to.write(&self.data[self.start..self.end]).await?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.start += n;
        Ok(n)
    }
}

/// QEMU 쪽 연결 하나
struct Client {
    rd: OwnedReadHalf,
    wr: OwnedWriteHalf,
    /// 이 연결이 보낸, 장치에 아직 넘기지 않은 것
    from: Pipe,
    sent: u64,
    owner: String,
}

impl Client {
    fn new(stream: UnixStream, owner: String) -> Self {
        let (rd, wr) = stream.into_split();
        Self {
            rd,
            wr,
            from: Pipe::new(),
            sent: 0,
            owner,
        }
    }

    fn reply(&self, next: bool) -> Reply {
        Reply {
            error: None,
            owner: Some(self.owner.clone()),
            next,
            sent: self.sent,
        }
    }

    /// 넘긴 것을 상대가 다 읽었는지
    fn read_all(&self) -> bool {
        unread(self.wr.as_ref()).is_ok_and(|n| n == 0)
    }
}

/// 유닉스 소켓에 넣었지만 상대가 아직 읽지 않은 양
#[cfg(target_os = "linux")]
pub fn unread(socket: &impl AsFd) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    let mut n: libc::c_int = 0;
    // SAFETY: SIOCOUTQ(=TIOCOUTQ)는 int 하나를 쓴다. fd는 빌린 동안 열려 있다.
    if unsafe { libc::ioctl(socket.as_fd().as_raw_fd(), libc::TIOCOUTQ, &mut n) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n)
}

/// Linux 밖에서는 중계를 돌리지 않는다(단위 시험만).
#[cfg(not(target_os = "linux"))]
pub fn unread(_socket: &impl AsFd) -> io::Result<i32> {
    Ok(0)
}

struct Hold {
    until: Instant,
    /// 원본이 다 읽었다. 이때부터 원본이 닫히면 다음 연결로 바꾼다.
    drained: bool,
    reply: Option<oneshot::Sender<Reply>>,
}

enum End {
    Device,
    Client,
    Replaced(Client),
}

/// 한 방향의 한 걸음(어느 쪽도 취소해도 잃지 않는다)
enum Step {
    Read(io::Result<usize>),
    Wrote(io::Result<usize>),
}

/// 비었으면 읽고, 있으면 넘긴다.
async fn step(
    pipe: &mut Pipe,
    from: &mut (impl AsyncReadExt + Unpin),
    to: &mut (impl AsyncWriteExt + Unpin),
) -> Step {
    if pipe.is_empty() {
        Step::Read(pipe.fill(from).await)
    } else {
        Step::Wrote(pipe.drain(to).await)
    }
}

/// 기다리는 연결이 먼저 보낸 것을 한 번 받아 둔다. 닫히면 0이다.
async fn early(next: &mut Option<Client>) -> io::Result<usize> {
    match next {
        Some(n) if n.from.is_empty() => n.from.fill(&mut n.rd).await,
        _ => std::future::pending().await,
    }
}

async fn tick(hold: &Option<Hold>) {
    match hold {
        Some(h) if h.drained => sleep_until(h.until).await,
        Some(_) => sleep(Duration::from_millis(2)).await,
        None => std::future::pending().await,
    }
}

/// 장치 연결 하나와 QEMU 쪽 연결(들)
struct Session {
    device: TcpStream,
    to_client: Pipe,
    current: Client,
    next: Option<Client>,
    hold: Option<Hold>,
}

impl Session {
    fn new(device: TcpStream, current: Client) -> Self {
        Self {
            device,
            to_client: Pipe::new(),
            current,
            next: None,
            hold: None,
        }
    }

    fn reply(&self) -> Reply {
        self.current.reply(self.next.is_some())
    }

    async fn run(mut self, requests: &mut mpsc::Receiver<Asked>) -> End {
        loop {
            let (device_rd, device_wr) = &mut self.device.split();
            let current = &mut self.current;
            tokio::select! {
                r = step(&mut self.to_client, device_rd, &mut current.wr),
                    if self.hold.is_none() || !self.to_client.is_empty() => match r {
                    Step::Read(Ok(1..)) => {}
                    Step::Read(_) => return End::Device,
                    Step::Wrote(Ok(n)) => current.sent += n as u64,
                    Step::Wrote(Err(_)) => return End::Client,
                },
                r = step(&mut current.from, &mut current.rd, device_wr) => match r {
                    Step::Read(Ok(1..)) | Step::Wrote(Ok(_)) => {}
                    Step::Wrote(Err(_)) => return End::Device,
                    Step::Read(_) => {
                        let ready = self.hold.take().is_some_and(|h| h.drained);
                        match self.next.take() {
                            Some(n) if ready => self.current = n,
                            _ => return End::Client,
                        }
                    }
                },
                r = early(&mut self.next) => {
                    if !matches!(r, Ok(1..)) {
                        self.next = None;
                    }
                }
                Some((request, stream, reply)) = requests.recv() => {
                    if let Some(end) = self.ask(request, stream, reply) {
                        return end;
                    }
                }
                () = tick(&self.hold) => self.check_hold(),
            }
        }
    }

    fn ask(
        &mut self,
        request: Request,
        stream: Option<UnixStream>,
        reply: oneshot::Sender<Reply>,
    ) -> Option<End> {
        match (request, stream) {
            (Request::Attach { next: true, owner }, Some(s)) => {
                self.next = Some(Client::new(s, owner));
            }
            (Request::Attach { next: false, owner }, Some(s)) => {
                let client = Client::new(s, owner);
                let _ = reply.send(client.reply(false));
                return Some(End::Replaced(client));
            }
            (Request::Attach { .. }, None) => {
                let _ = reply.send(failed("no connection came with the request"));
                return None;
            }
            (Request::Hold, _) => {
                self.hold = Some(Hold {
                    until: Instant::now() + HOLD_MAX,
                    drained: false,
                    reply: Some(reply),
                });
                return None;
            }
            (Request::Release, _) => self.hold = None,
            (Request::Status, _) => {}
        }
        let _ = reply.send(self.reply());
        None
    }

    fn check_hold(&mut self) {
        let answer = self.reply();
        let Some(hold) = &mut self.hold else { return };
        if !hold.drained && self.to_client.is_empty() && self.current.read_all() {
            hold.drained = true;
            if let Some(r) = hold.reply.take() {
                let _ = r.send(answer);
            }
        } else if Instant::now() >= hold.until {
            if let Some(r) = hold.reply.take() {
                let _ = r.send(failed("the VM does not read from the USB device"));
            }
            self.hold = None;
        }
    }
}

/// 제어 연결 하나: 한 줄을 받아 답한다. root나 중계와 같은 사용자만 받는다.
async fn serve(stream: UnixStream, requests: mpsc::Sender<Asked>) {
    let me = rustix::process::geteuid().as_raw();
    if !stream
        .peer_cred()
        .is_ok_and(|c| c.uid() == 0 || c.uid() == me)
    {
        return;
    }
    let Ok(Ok((line, fd))) = timeout(ASK_MAX, receive(&stream)).await else {
        return;
    };
    let client = fd.map(std::os::unix::net::UnixStream::from).and_then(|s| {
        s.set_nonblocking(true).ok()?;
        UnixStream::from_std(s).ok()
    });
    let answer = match serde_json::from_slice(&line) {
        Ok(request) => {
            let (tx, rx) = oneshot::channel();
            match requests.send((request, client, tx)).await {
                Ok(()) => rx.await.unwrap_or_else(|_| failed("the USB session ended")),
                Err(_) => return,
            }
        }
        Err(e) => failed(&format!("bad request: {e}")),
    };
    let mut stream = stream;
    let mut out = serde_json::to_vec(&answer).unwrap_or_default();
    out.push(b'\n');
    let _ = stream.write_all(&out).await;
}

/// 줄 하나와 함께 온 fd 하나
async fn receive(stream: &UnixStream) -> io::Result<(Vec<u8>, Option<OwnedFd>)> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    let (mut line, mut fd) = (Vec::new(), None);
    loop {
        let mut buf = [0u8; MAX_LINE];
        let n = stream
            .async_io(Interest::READABLE, || {
                let mut space =
                    [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut control = RecvAncillaryBuffer::new(&mut space);
                let r = recvmsg(
                    stream,
                    &mut [IoSliceMut::new(&mut buf)],
                    &mut control,
                    RecvFlags::empty(),
                )?;
                for m in control.drain() {
                    if let RecvAncillaryMessage::ScmRights(fds) = m {
                        fd = fds.last().or(fd.take());
                    }
                }
                Ok(r.bytes)
            })
            .await?;
        line.extend_from_slice(&buf[..n]);
        if let Some(end) = line.iter().position(|b| *b == b'\n') {
            line.truncate(end);
            return Ok((line, fd));
        }
        if n == 0 || line.len() > MAX_LINE {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

/// 중계에 명령 하나를 보내고 답을 받는다. `client`(QEMU 쪽 연결의 한쪽)는 `attach`에만 넘긴다.
pub async fn ask(control: &Path, request: Request, client: Option<OwnedFd>) -> io::Result<Reply> {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
    let talk = async {
        let mut stream = UnixStream::connect(control).await?;
        let mut line = serde_json::to_vec(&request)?;
        line.push(b'\n');
        let fds: Vec<_> = client.iter().map(AsFd::as_fd).collect();
        // 한 줄은 소켓 버퍼보다 훨씬 작아 한 번에 들어간다.
        let n = stream
            .async_io(Interest::WRITABLE, || {
                let mut space =
                    [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut ancillary = SendAncillaryBuffer::new(&mut space);
                if !fds.is_empty() {
                    ancillary.push(SendAncillaryMessage::ScmRights(&fds));
                }
                Ok(sendmsg(
                    &stream,
                    &[IoSlice::new(&line)],
                    &mut ancillary,
                    SendFlags::empty(),
                )?)
            })
            .await?;
        if n != line.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let mut answer = Vec::new();
        (&mut stream)
            .take(MAX_LINE as u64)
            .read_to_end(&mut answer)
            .await?;
        let reply: Reply = serde_json::from_slice(&answer)?;
        match reply.error {
            Some(e) => Err(io::Error::other(e)),
            None => Ok(reply),
        }
    };
    timeout(ASK_MAX, talk)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    /// 가짜 장치: `usbredirect` 대신 시험이 듣는 주소에 중계가 붙는다.
    struct Bench {
        dir: tempfile::TempDir,
        device: TcpListener,
        relay: tokio::task::JoinHandle<io::Result<()>>,
    }

    impl Bench {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let device = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let relay = Relay {
                command: vec!["sleep".into(), "60".into()],
                address: device.local_addr().unwrap(),
                control: dir.path().join("ctl"),
            };
            let relay = tokio::spawn(relay.run());
            while !dir.path().join("ctl").exists() {
                sleep(Duration::from_millis(5)).await;
            }
            Self { dir, device, relay }
        }

        async fn ask(&self, request: Request) -> io::Result<Reply> {
            ask(&self.dir.path().join("ctl"), request, None).await
        }

        /// QEMU 쪽 연결을 붙인다.
        async fn attach(&self, next: bool) -> UnixStream {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            ask(
                &self.dir.path().join("ctl"),
                Request::Attach {
                    next,
                    owner: if next { "target" } else { "source" }.into(),
                },
                Some(theirs.into()),
            )
            .await
            .unwrap();
            ours.set_nonblocking(true).unwrap();
            UnixStream::from_std(ours).unwrap()
        }

        async fn device(&self) -> TcpStream {
            timeout(Duration::from_secs(5), self.device.accept())
                .await
                .unwrap()
                .unwrap()
                .0
        }
    }

    async fn expect(from: &mut (impl AsyncReadExt + Unpin), want: &[u8]) {
        let mut got = vec![0; want.len()];
        timeout(Duration::from_secs(5), from.read_exact(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, want);
    }

    async fn closed(from: &mut (impl AsyncReadExt + Unpin)) {
        let mut b = [0];
        let r = timeout(Duration::from_secs(5), from.read(&mut b))
            .await
            .unwrap();
        assert!(matches!(r, Ok(0) | Err(_)), "{r:?}");
    }

    #[tokio::test]
    async fn carries_bytes_and_opens_the_device_again_for_a_new_client() {
        let b = Bench::new().await;
        assert_eq!(b.ask(Request::Status).await.unwrap(), Reply::default());
        assert!(b.ask(Request::Hold).await.is_err());
        let mut vm = b.attach(false).await;
        let mut dev = b.device().await;
        dev.write_all(b"hello").await.unwrap();
        expect(&mut vm, b"hello").await;
        vm.write_all(b"data").await.unwrap();
        expect(&mut dev, b"data").await;
        let status = b.ask(Request::Status).await.unwrap();
        assert_eq!(
            (status.owner.as_deref(), status.next, status.sent),
            (Some("source"), false, 5)
        );
        // VM이 끊으면 장치도 놓고, 다음 연결은 장치를 새로 연다.
        drop(vm);
        closed(&mut dev).await;
        let mut vm = b.attach(false).await;
        let mut dev = b.device().await;
        dev.write_all(b"again").await.unwrap();
        expect(&mut vm, b"again").await;
        // 바꿔 붙이면 앞 연결이 닫힌다.
        let _other = b.attach(false).await;
        closed(&mut vm).await;
        // 장치가 사라지면 중계가 끝난다.
        drop(dev);
        drop(b.device().await);
        assert!(
            timeout(Duration::from_secs(5), b.relay)
                .await
                .unwrap()
                .unwrap()
                .is_ok()
        );
    }

    /// 양쪽이 계속 보내는 중에 바꿔 끼운다: 한 바이트도 잃거나 두 번 가지 않는다.
    #[tokio::test]
    async fn switches_to_the_migration_target_without_losing_a_byte() {
        const N: u32 = 200_000;
        let b = Bench::new().await;
        let mut source = b.attach(false).await;
        let dev = b.device().await;
        let (mut dev_rd, mut dev_wr) = dev.into_split();
        let writer = tokio::spawn(async move {
            for chunk in (0..N).collect::<Vec<_>>().chunks(1000) {
                let bytes: Vec<u8> = chunk.iter().flat_map(|i| i.to_be_bytes()).collect();
                dev_wr.write_all(&bytes).await.unwrap();
            }
            dev_wr
        });
        let mut target = b.attach(true).await;
        target.write_all(b"-target").await.unwrap();
        let mut got = vec![0; 40_000];
        source.read_exact(&mut got).await.unwrap();
        // 멈춘 뒤 원본이 읽는 것은 답이 말하는 만큼이고, 더 오지 않는다.
        let ctl = b.dir.path().join("ctl");
        let hold = tokio::spawn(async move { ask(&ctl, Request::Hold, None).await.unwrap() });
        let mut buf = vec![0; 65536];
        while let Ok(n) = timeout(Duration::from_millis(300), source.read(&mut buf)).await {
            got.extend_from_slice(&buf[..n.unwrap()]);
        }
        let held = hold.await.unwrap();
        assert!(held.next);
        assert_eq!(held.sent, got.len() as u64);
        // 원본이 늦게 보낸 것도 대상의 것보다 먼저 간다.
        source.write_all(b"late").await.unwrap();
        drop(source);
        expect(&mut dev_rd, b"late-target").await;
        let mut rest = vec![0; N as usize * 4 - got.len()];
        target.read_exact(&mut rest).await.unwrap();
        got.extend(rest);
        let want: Vec<u8> = (0..N).flat_map(u32::to_be_bytes).collect();
        assert!(got == want);
        let status = b.ask(Request::Status).await.unwrap();
        assert_eq!(
            (status.owner.as_deref(), status.next),
            (Some("target"), false)
        );
        drop(writer.await.unwrap());
    }

    #[tokio::test]
    async fn a_failed_migration_leaves_the_source_attached() {
        let b = Bench::new().await;
        let mut source = b.attach(false).await;
        let mut dev = b.device().await;
        let target = b.attach(true).await;
        b.ask(Request::Hold).await.unwrap();
        dev.write_all(b"while held").await.unwrap();
        drop(target);
        assert!(
            timeout(Duration::from_millis(100), source.readable())
                .await
                .is_err()
        );
        let r = b.ask(Request::Release).await.unwrap();
        assert!(!r.next);
        expect(&mut source, b"while held").await;
    }

    /// 멈추지 않은 채 원본이 닫히면 대상은 앞 세션을 잇지 않는다.
    #[tokio::test]
    async fn a_source_that_dies_ends_the_session() {
        let b = Bench::new().await;
        let source = b.attach(false).await;
        let mut dev = b.device().await;
        let mut target = b.attach(true).await;
        drop(source);
        closed(&mut target).await;
        closed(&mut dev).await;
        assert_eq!(b.ask(Request::Status).await.unwrap(), Reply::default());
    }
}
