//! USB 중계(계획 187 §2): 장치 하나의 `usbredirect` 연결을 붙든 채 QEMU 쪽 연결만 바꾼다. `orbivisord usb-relay`가 장치가 꽂힌
//! 노드에서 돌린다.
//!
//! 데몬이 제어 소켓으로 명령 한 줄(JSON)을 보내고 답 한 줄을 받는다([`ask`]). QEMU 쪽 연결은 데몬이 만든 socketpair의 한쪽을
//! 명령과 함께 넘긴다(SCM_RIGHTS). 그래서 가둔 QEMU가 중계의 소켓에 붙을 일이 없다.
//!
//! 실시간 마이그레이션(§2.2): 대상의 연결을 `attach {next}`로 먼저 걸고, 원본이 멈추면 `hold`로 장치 → 원본을 멈춘다. 멈춘 QEMU는
//! 소켓을 읽지 않으므로 VM의 노드가 원본이 읽지 않은 것을 되찾아 `handover`로 돌려준다. 그 뒤 원본이 닫으면 대상이 그것부터 이어
//! 받는다. `handover` 없이 원본이 닫히면 세션을 끝내고 다음 연결에서 장치를 새로 연다: 바이트를 잃은 흐름을 잇지 않는다.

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

use crate::usb_filter::Filter;

/// `hold`의 상한: 넘으면 다시 흘린다(장치가 게스트에서 한 번 다시 붙을 수 있다).
pub const HOLD_MAX: Duration = Duration::from_secs(10);
/// `usbredirect`가 뜰 때까지
const OPEN_MAX: Duration = Duration::from_secs(5);
/// 제어 명령 한 줄을 주고받는 상한
const ASK_MAX: Duration = Duration::from_secs(15);
const MAX_LINE: usize = 4096;
const CHUNK: usize = 64 * 1024;
/// `handover`가 돌려주는 것의 상한(유닉스 소켓 버퍼보다 넉넉하다)
pub const TAIL_MAX: usize = 4 * 1024 * 1024;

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
    /// 장치 → 지금 연결을 멈춘다. 답의 `sent` 뒤로는 넘기지 않는다.
    Hold,
    /// 멈춘 뒤 원본이 읽지 않은 `len`바이트를 함께 넘긴 연결로 돌려준다. 원본이 닫히면 대상이, 풀면 원본이 그것부터 받는다.
    Handover {
        len: usize,
    },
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
    /// 넘긴 것 가운데 상대가 아직 읽지 않은 것이 있다.
    #[serde(default)]
    pub unread: bool,
    /// 중계가 여는 장치(`버스-번호`). 뽑았다 꽂으면 번호가 바뀐다.
    #[serde(default)]
    pub device: String,
}

/// 중계 설정
pub struct Relay {
    pub device: String,
    /// 장치를 여는 명령(`usbredirect --device … --as {address}`)
    pub command: Vec<String>,
    /// 그 명령이 듣는 주소(중계의 비공개 네트워크 이름공간의 루프백)
    pub address: SocketAddr,
    pub control: PathBuf,
}

/// 명령과 함께 온 것
enum Given {
    Client(UnixStream),
    Tail(Vec<u8>),
}

type Asked = (Request, Option<Given>, oneshot::Sender<Reply>);
/// 새 연결과, 장치를 연 뒤에 할 답
type Waiting = (Client, oneshot::Sender<Reply>);

impl Relay {
    /// 장치가 사라질 때까지 돈다.
    pub async fn run(self) -> io::Result<()> {
        let listener = UnixListener::bind(&self.control)?;
        let (tx, mut requests) = mpsc::channel::<Asked>(4);
        let device = self.device.clone();
        let server = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((s, _)) => drop(tokio::spawn(serve(s, tx.clone(), device.clone()))),
                    Err(_) => sleep(Duration::from_millis(100)).await,
                }
            }
        });
        let mut client: Option<Waiting> = None;
        let done = loop {
            let (client_now, reply) = match client.take() {
                Some(c) => c,
                None => wait_client(&mut requests).await,
            };
            let (device, child) = match self.open().await {
                Ok(d) => d,
                Err(e) => {
                    let _ = reply.send(failed(&e.to_string()));
                    // 답이 나갈 틈을 준다(끝나면 소켓과 함께 사라진다).
                    sleep(Duration::from_millis(100)).await;
                    break Err(e);
                }
            };
            let _ = reply.send(client_now.reply(false));
            let end = Session::new(device, client_now).run(&mut requests).await;
            stop(child).await;
            match end {
                End::Device => break Ok(()),
                End::Client => {}
                End::Replaced(c, reply) => client = Some((c, reply)),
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
async fn wait_client(requests: &mut mpsc::Receiver<Asked>) -> Waiting {
    loop {
        let Some((request, stream, reply)) = requests.recv().await else {
            return std::future::pending().await;
        };
        let answer = match (request, stream) {
            (Request::Attach { next: false, owner }, Some(Given::Client(s))) => {
                return (Client::new(s, owner), reply);
            }
            (Request::Status, _) => Reply::default(),
            _ => failed("no VM is attached to the USB device"),
        };
        let _ = reply.send(answer);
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

    /// 넘겼던 `tail`을 돌려받아 남은 것보다 먼저 넘긴다.
    fn put_back(&mut self, tail: &[u8]) {
        let mut data = [tail, self.rest()].concat();
        (self.start, self.end) = (0, data.len());
        data.resize(data.len().max(CHUNK), 0);
        self.data = data.into();
    }

    fn rest(&self) -> &[u8] {
        &self.data[self.start..self.end]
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
        let n = to.write(self.rest()).await?;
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
            unread: !self.read_all(),
            device: String::new(),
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

/// VM의 노드가 쥔 QEMU 쪽 소켓의 사본. 멈춘 QEMU가 읽지 않은 것을 되찾는 데 쓴다. 쥔 동안은 QEMU가 닫아도 중계가 모르므로
/// QEMU가 끝날 때 버린다.
pub struct QemuEnd {
    fd: OwnedFd,
    /// 되찾은 것을 아직 돌려주지 못했다. 이대로 버리면 흐름에 구멍이 나므로 연결을 끊는다.
    taken: bool,
}

impl QemuEnd {
    pub fn new(fd: OwnedFd) -> Self {
        Self { fd, taken: false }
    }

    /// QEMU가 읽지 않은 것을 모두 읽는다. `arrived`가 참이 된 뒤에는 더 오지 않는다. QEMU가 멈춘 동안에만 부른다.
    pub async fn take_back(&mut self, arrived: impl Fn() -> bool) -> io::Result<Vec<u8>> {
        use rustix::net::{RecvFlags, recv};
        let (mut tail, mut buf) = (Vec::new(), vec![0; CHUNK]);
        loop {
            let last = arrived();
            loop {
                match recv(&self.fd, &mut buf, RecvFlags::DONTWAIT) {
                    Ok((0, _)) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok((n, _)) => {
                        self.taken = true;
                        tail.extend_from_slice(&buf[..n]);
                    }
                    Err(rustix::io::Errno::AGAIN) => break,
                    Err(e) => return Err(e.into()),
                }
                if tail.len() > TAIL_MAX {
                    return Err(io::Error::other("too much data is waiting"));
                }
            }
            if last {
                return Ok(tail);
            }
            sleep(Duration::from_millis(1)).await;
        }
    }

    /// 되찾은 것을 중계에 돌려주었다.
    pub fn returned(&mut self) {
        self.taken = false;
    }
}

impl Drop for QemuEnd {
    fn drop(&mut self) {
        if self.taken {
            let _ = rustix::net::shutdown(&self.fd, rustix::net::Shutdown::Both);
        }
    }
}

struct Hold {
    until: Instant,
    /// 원본이 읽지 않아 돌려받은 것. 있어야 원본이 닫힐 때 다음 연결로 바꾼다.
    tail: Option<Vec<u8>>,
}

enum End {
    Device,
    Client,
    Replaced(Client, oneshot::Sender<Reply>),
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

async fn expired(hold: &Option<Hold>) {
    match hold {
        Some(h) => sleep_until(h.until).await,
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
    filter: Filter,
}

impl Session {
    fn new(device: TcpStream, current: Client) -> Self {
        Self {
            device,
            to_client: Pipe::new(),
            current,
            next: None,
            hold: None,
            filter: Filter::default(),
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
                    if self.hold.is_none() => match r {
                    Step::Read(Ok(1..)) => self.filter.from_device(self.to_client.rest()),
                    Step::Read(_) => return End::Device,
                    Step::Wrote(Ok(n)) => current.sent += n as u64,
                    Step::Wrote(Err(_)) => return End::Client,
                },
                r = step(&mut current.from, &mut current.rd, device_wr) => match r {
                    Step::Read(Ok(1..)) => {
                        if refused(&mut self.filter, current) {
                            return End::Client;
                        }
                    }
                    Step::Wrote(Ok(_)) => {}
                    Step::Wrote(Err(_)) => return End::Device,
                    Step::Read(_) => {
                        let tail = self.hold.take().and_then(|h| h.tail);
                        let (Some(next), Some(tail)) = (self.next.take(), tail) else {
                            return End::Client;
                        };
                        if refused(&mut self.filter, &next) {
                            return End::Client;
                        }
                        self.current = next;
                        self.to_client.put_back(&tail);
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
                () = expired(&self.hold) => self.release(),
            }
        }
    }

    fn ask(
        &mut self,
        request: Request,
        given: Option<Given>,
        reply: oneshot::Sender<Reply>,
    ) -> Option<End> {
        match (request, given) {
            (Request::Attach { next: true, owner }, Some(Given::Client(s))) => {
                self.next = Some(Client::new(s, owner));
            }
            (Request::Attach { next: false, owner }, Some(Given::Client(s))) => {
                return Some(End::Replaced(Client::new(s, owner), reply));
            }
            (Request::Attach { .. }, _) => {
                let _ = reply.send(failed("no connection came with the request"));
                return None;
            }
            (Request::Hold, _) => {
                self.release();
                self.hold = Some(Hold {
                    until: Instant::now() + HOLD_MAX,
                    tail: None,
                });
            }
            (Request::Handover { .. }, given) => {
                match (&mut self.hold, given) {
                    (Some(h), Some(Given::Tail(t))) => h.tail = Some(t),
                    _ => {
                        let _ = reply.send(failed("the USB device is not paused"));
                        return None;
                    }
                };
            }
            (Request::Release, _) => self.release(),
            (Request::Status, _) => {}
        }
        let _ = reply.send(self.reply());
        None
    }

    /// 멈춤을 푼다. 돌려받은 것이 있으면 지금 연결에 다시 넘긴다.
    fn release(&mut self) {
        if let Some(tail) = self.hold.take().and_then(|h| h.tail) {
            self.to_client.put_back(&tail);
        }
    }
}

/// 이 연결이 막 보낸 것을 장치에 넘기면 안 되는지
fn refused(filter: &mut Filter, client: &Client) -> bool {
    match filter.from_client(client.from.rest()) {
        Ok(()) => false,
        Err(why) => {
            eprintln!("the VM {} sent {why}; disconnecting it", client.owner);
            true
        }
    }
}

/// 제어 연결 하나: 한 줄을 받아 답한다. root나 중계와 같은 사용자만 받는다.
async fn serve(stream: UnixStream, requests: mpsc::Sender<Asked>, device: String) {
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
    let given = fd.map(std::os::unix::net::UnixStream::from).and_then(|s| {
        s.set_nonblocking(true).ok()?;
        UnixStream::from_std(s).ok()
    });
    let mut answer = match serde_json::from_slice(&line) {
        Ok(request) => {
            let given = match (&request, given) {
                (Request::Handover { len }, Some(s)) => match read_tail(s, *len).await {
                    Some(tail) => Some(Given::Tail(tail)),
                    None => return,
                },
                (_, s) => s.map(Given::Client),
            };
            let (tx, rx) = oneshot::channel();
            match requests.send((request, given, tx)).await {
                Ok(()) => rx.await.unwrap_or_else(|_| failed("the USB session ended")),
                Err(_) => return,
            }
        }
        Err(e) => failed(&format!("bad request: {e}")),
    };
    answer.device = device;
    let mut stream = stream;
    let mut out = serde_json::to_vec(&answer).unwrap_or_default();
    out.push(b'\n');
    let _ = stream.write_all(&out).await;
}

/// `handover`와 함께 온 `len`바이트. 모자라거나 남으면 없다.
async fn read_tail(stream: UnixStream, len: usize) -> Option<Vec<u8>> {
    if len > TAIL_MAX {
        return None;
    }
    let mut tail = Vec::with_capacity(len);
    let mut stream = stream.take(len as u64 + 1);
    timeout(ASK_MAX, stream.read_to_end(&mut tail))
        .await
        .ok()?
        .ok()?;
    (tail.len() == len).then_some(tail)
}

/// 원본이 읽지 않은 `tail`을 중계에 돌려준다.
pub fn handover(tail: Vec<u8>) -> io::Result<(Request, OwnedFd)> {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
    ours.set_nonblocking(true)?;
    let mut ours = UnixStream::from_std(ours)?;
    let request = Request::Handover { len: tail.len() };
    tokio::spawn(async move { ours.write_all(&tail).await });
    Ok((request, theirs.into()))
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

/// 중계에 명령 하나를 보내고 답을 받는다. `client`는 `attach`면 QEMU 쪽 연결의 한쪽, `handover`면 [`handover`]가 만든 것이다.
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
    use crate::usb_filter::message::{data, hello, narrow};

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
                device: "001-004".into(),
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

        /// QEMU 쪽 연결을 붙인다. 첫 연결이면 장치가 열리고, 양쪽이 hello를 주고받는다.
        async fn attach(&self) -> (UnixStream, TcpStream) {
            let (mut ours, dev) = tokio::join!(self.connect(false), self.device());
            let mut dev = dev;
            dev.write_all(&hello(0)).await.unwrap();
            expect(&mut ours, &hello(0)).await;
            ours.write_all(&hello(0)).await.unwrap();
            expect(&mut dev, &hello(0)).await;
            (ours, dev)
        }

        async fn connect(&self, next: bool) -> UnixStream {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let owner = if next { "target" } else { "source" }.into();
            let request = Request::Attach { next, owner };
            let control = self.dir.path().join("ctl");
            ask(&control, request, Some(theirs.into())).await.unwrap();
            ours.set_nonblocking(true).unwrap();
            UnixStream::from_std(ours).unwrap()
        }

        /// 원본이 읽지 않은 것을 되찾아 돌려준다(VM의 노드가 하는 일).
        async fn give_back(&self, source: &UnixStream) -> io::Result<()> {
            let mut end = QemuEnd::new(source.as_fd().try_clone_to_owned().unwrap());
            let (request, fd) = handover(end.take_back(|| true).await?)?;
            ask(&self.dir.path().join("ctl"), request, Some(fd)).await?;
            end.returned();
            Ok(())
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
        let idle = b.ask(Request::Status).await.unwrap();
        assert_eq!((idle.owner, idle.device.as_str()), (None, "001-004"));
        assert!(b.ask(Request::Hold).await.is_err());
        let (mut vm, mut dev) = b.attach().await;
        dev.write_all(b"hello").await.unwrap();
        expect(&mut vm, b"hello").await;
        vm.write_all(&data(b"data")).await.unwrap();
        expect(&mut dev, &data(b"data")).await;
        let status = b.ask(Request::Status).await.unwrap();
        assert_eq!(
            (status.owner.as_deref(), status.next, status.sent),
            (Some("source"), false, 5 + hello(0).len() as u64)
        );
        // VM이 끊으면 장치도 놓고, 다음 연결은 장치를 새로 연다.
        drop(vm);
        closed(&mut dev).await;
        let (mut vm, mut dev) = b.attach().await;
        dev.write_all(b"again").await.unwrap();
        expect(&mut vm, b"again").await;
        // 바꿔 붙이면 앞 연결이 닫힌다.
        let (_other, dev) = b.attach().await;
        closed(&mut vm).await;
        // 장치가 사라지면 중계가 끝난다.
        drop(dev);
        let end = timeout(Duration::from_secs(5), b.relay).await;
        assert!(end.unwrap().unwrap().is_ok());
    }

    /// 양쪽이 계속 보내는 중에 바꿔 끼운다. 멈춘 원본은 QEMU처럼 아무것도 읽지 않는다: 한 바이트도 잃거나 두 번 가지 않는다.
    #[tokio::test]
    async fn switches_to_the_migration_target_without_losing_a_byte() {
        const N: u32 = 200_000;
        let b = Bench::new().await;
        let (mut source, dev) = b.attach().await;
        let (mut dev_rd, mut dev_wr) = dev.into_split();
        let writer = tokio::spawn(async move {
            for chunk in (0..N).collect::<Vec<_>>().chunks(1000) {
                let bytes: Vec<u8> = chunk.iter().flat_map(|i| i.to_be_bytes()).collect();
                dev_wr.write_all(&bytes).await.unwrap();
            }
            dev_wr
        });
        let mut target = b.connect(true).await;
        target.write_all(&data(b"target")).await.unwrap();
        let mut got = vec![0; 40_000];
        source.read_exact(&mut got).await.unwrap();
        // 실패한 이동이 한 번 끼어도 이어진다.
        for release in [true, false] {
            let held = b.ask(Request::Hold).await.unwrap();
            assert!(held.next);
            #[cfg(target_os = "linux")]
            assert!(held.unread);
            b.give_back(&source).await.unwrap();
            if release {
                b.ask(Request::Release).await.unwrap();
                let mut more = vec![0; 40_000];
                source.read_exact(&mut more).await.unwrap();
                got.extend(more);
            }
        }
        // 원본이 늦게 보낸 것도 대상의 것보다 먼저 간다.
        source.write_all(&data(b"late")).await.unwrap();
        drop(source);
        expect(&mut dev_rd, &[data(b"late"), data(b"target")].concat()).await;
        let mut rest = vec![0; N as usize * 4 - got.len()];
        let all = target.read_exact(&mut rest);
        timeout(Duration::from_secs(5), all).await.unwrap().unwrap();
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
        let (mut source, mut dev) = b.attach().await;
        let target = b.connect(true).await;
        b.ask(Request::Hold).await.unwrap();
        dev.write_all(b"while held").await.unwrap();
        drop(target);
        sleep(Duration::from_millis(100)).await;
        let held = source.try_read(&mut [0; 1]).unwrap_err();
        assert_eq!(held.kind(), io::ErrorKind::WouldBlock);
        let r = b.ask(Request::Release).await.unwrap();
        assert!(!r.next);
        expect(&mut source, b"while held").await;
        // 푼 뒤에 온 것은 받지 않는다: 순서가 어긋난다.
        assert!(b.give_back(&source).await.is_err());
    }

    /// 읽지 않은 것을 돌려받지 못한 채 원본이 닫히면 대상은 앞 세션을 잇지 않는다.
    #[tokio::test]
    async fn a_source_that_leaves_without_a_handover_ends_the_session() {
        for held in [false, true] {
            let b = Bench::new().await;
            let (source, mut dev) = b.attach().await;
            let mut target = b.connect(true).await;
            if held {
                b.ask(Request::Hold).await.unwrap();
            }
            drop(source);
            closed(&mut target).await;
            closed(&mut dev).await;
            assert_eq!(b.ask(Request::Status).await.unwrap().owner, None);
        }
    }

    #[tokio::test]
    async fn a_dangerous_request_never_reaches_the_device() {
        let b = Bench::new().await;
        let (mut vm, mut dev) = b.attach().await;
        vm.write_all(&narrow(12, &[1, 8, 1])).await.unwrap();
        closed(&mut vm).await;
        closed(&mut dev).await;
    }

    #[tokio::test]
    async fn a_device_that_does_not_open_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let control = dir.path().join("ctl");
        let relay = Relay {
            device: "001-004".into(),
            command: vec!["false".into()],
            address: "127.0.0.1:1".parse().unwrap(),
            control: control.clone(),
        };
        let relay = tokio::spawn(relay.run());
        while !control.exists() {
            sleep(Duration::from_millis(5)).await;
        }
        let (_ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let owner = "source".into();
        let attach = Request::Attach { next: false, owner };
        let e = ask(&control, attach, Some(theirs.into()))
            .await
            .unwrap_err();
        assert!(
            e.to_string().starts_with("cannot open the USB device"),
            "{e}"
        );
        assert!(relay.await.unwrap().is_err());
    }
}
