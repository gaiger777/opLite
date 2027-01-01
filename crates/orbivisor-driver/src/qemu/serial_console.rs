//! 강한 격리 컨테이너(계획 176)의 글자 콘솔. QEMU의 직렬 소켓은 하나만 붙을 수 있어, 데몬이 붙어 [`Console`]로 여럿에게 나눈다.
//! 늘 읽어 두므로 보는 이가 없거나 느려도 게스트가 막히지 않는다.

use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::container::console::{Console, Input, Typed};

/// 실행 디렉터리에서 보는 이가 붙는 소켓
pub(super) const SOCKET: &str = "con.sock";
const RETRY: Duration = Duration::from_millis(500);

/// 직렬 소켓 `serial`을 `listen`에 붙는 이들과 잇는다. 끊기면 다시 붙는다. 돌려준 작업을 멈추면 듣기도 끝난다.
pub(super) fn attach(
    serial: PathBuf,
    listen: &Path,
    mut log: Option<File>,
) -> io::Result<JoinHandle<()>> {
    let (console, mut input) = Console::listen(listen)?;
    Ok(tokio::spawn(async move {
        loop {
            if let Ok(stream) = UnixStream::connect(&serial).await {
                pump(stream, &console, &mut input, &mut log).await;
            }
            tokio::time::sleep(RETRY).await;
        }
    }))
}

/// 직렬 쪽이 끊길 때까지 잇는다.
async fn pump(
    serial: UnixStream,
    console: &Console,
    input: &mut mpsc::Receiver<Input>,
    log: &mut Option<File>,
) {
    let mut buf = [0u8; 4096];
    let mut typed = Typed::default();
    loop {
        tokio::select! {
            ready = serial.readable() => {
                let read = ready.and_then(|()| serial.try_read(&mut buf));
                match read {
                    Ok(n @ 1..) => {
                        console.put(&buf[..n]);
                        if let Some(Err(e)) = log.as_mut().map(|l| l.write_all(&buf[..n])) {
                            tracing::debug!(error = %e, "cannot write the console log");
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Ok(_) | Err(_) => return,
                }
            }
            ready = serial.writable(), if !typed.next().is_empty() => {
                typed.wrote(ready.and_then(|()| serial.try_write(typed.next())));
            }
            Some(input) = input.recv() => match input {
                Input::Keys(keys) => typed.add(&keys),
                // 직렬 포트에는 화면 크기가 없다.
                Input::Size { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    use super::*;

    async fn read(stream: &mut UnixStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0; n];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut buf));
        read.await.expect("console output").unwrap();
        buf
    }

    /// 둘이 같은 출력을 보고, 크기 틀은 게스트에 가지 않고, 끊기면 다시 붙고, 작업을 멈추면 붙은 이도 끊긴다.
    #[tokio::test]
    async fn one_serial_port_is_shared() {
        let dir = tempfile::tempdir().unwrap();
        let (serial, listen) = (dir.path().join("tty.sock"), dir.path().join(SOCKET));
        let log = dir.path().join("serial.log");
        let task = attach(serial.clone(), &listen, Some(File::create(&log).unwrap())).unwrap();
        let qemu = UnixListener::bind(&serial).unwrap();
        let (mut guest, _) = qemu.accept().await.unwrap();
        let mut a = UnixStream::connect(&listen).await.unwrap();
        let mut b = UnixStream::connect(&listen).await.unwrap();
        guest.write_all(b"login: ").await.unwrap();
        assert_eq!(read(&mut a, 7).await, b"login: ");
        assert_eq!(read(&mut b, 7).await, b"login: ");
        a.write_all(b"\x01\x00\x50\x00\x18\x00\x00\x05root\n")
            .await
            .unwrap();
        assert_eq!(read(&mut guest, 5).await, b"root\n");

        drop(guest);
        let (mut guest, _) = qemu.accept().await.unwrap();
        guest.write_all(b"again").await.unwrap();
        assert_eq!(read(&mut a, 5).await, b"again");
        assert_eq!(std::fs::read(&log).unwrap(), b"login: again");

        task.abort();
        let closed = tokio::time::timeout(Duration::from_secs(5), a.read(&mut [0; 1])).await;
        assert!(matches!(closed.expect("closed"), Ok(0) | Err(_)));
        let refused = async {
            while UnixStream::connect(&listen).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), refused)
            .await
            .expect("the console stops listening");
    }

    /// 게스트가 늦게 읽어도 크게 붙여넣은 글이 잘리지 않고, 그동안 출력도 나온다.
    #[tokio::test]
    async fn a_large_paste_arrives_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (serial, listen) = (dir.path().join("tty.sock"), dir.path().join(SOCKET));
        let qemu = UnixListener::bind(&serial).unwrap();
        let task = attach(serial, &listen, None).unwrap();
        let (mut guest, _) = qemu.accept().await.unwrap();
        let mut viewer = UnixStream::connect(&listen).await.unwrap();
        let text: Vec<u8> = (0..400_000u32).map(|i| b'a' + (i % 23) as u8).collect();
        for part in text.chunks(50_000) {
            viewer.write_u8(0).await.unwrap();
            viewer.write_u16(part.len() as u16).await.unwrap();
            viewer.write_all(part).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        guest.write_all(b"busy").await.unwrap();
        assert_eq!(read(&mut viewer, 4).await, b"busy");
        assert!(read(&mut guest, text.len()).await == text);
        task.abort();
    }

    /// 보는 이도 게스트도 읽지 않을 때 출력이 계속 흐른다.
    #[tokio::test]
    async fn nobody_blocks_the_guest() {
        let dir = tempfile::tempdir().unwrap();
        let (serial, listen) = (dir.path().join("tty.sock"), dir.path().join(SOCKET));
        let qemu = UnixListener::bind(&serial).unwrap();
        let task = attach(serial, &listen, None).unwrap();
        let (mut guest, _) = qemu.accept().await.unwrap();
        let mut stuck = UnixStream::connect(&listen).await.unwrap();
        let mut keys = vec![0, 0xff, 0xff];
        keys.resize(3 + 0xffff, b'k');
        let typing = async {
            for _ in 0..64 {
                stuck.write_all(&keys).await.unwrap();
            }
        };
        let printing = async {
            for _ in 0..2000 {
                guest.write_all(&[b'x'; 4096]).await.unwrap();
            }
        };
        let both = async { tokio::join!(typing, printing) };
        tokio::time::timeout(Duration::from_secs(20), both)
            .await
            .expect("the guest is not blocked");
        task.abort();
    }
}
