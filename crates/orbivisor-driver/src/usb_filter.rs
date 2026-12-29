//! QEMU가 `usbredirect`에 보내는 usbredir 메시지를 센다(계획 187 §5). 빼앗긴 QEMU가 장치 쪽 프로그램의 알려진 결함을 부르는
//! 요청(CVE-2026-92382: 전송 하나짜리 등시성 OUT 흐름)을 보내면 세션을 끝낸다. QEMU는 이런 요청을 만들지 않는다.
//!
//! 메시지는 `종류 u32 · 길이 u32 · 번호 · 본문(길이)`이고 정수는 노드의 바이트 순서다. 번호는 양쪽 hello가 모두 64비트를 알리면 u64,
//! 아니면 u32다. 첫 메시지는 양쪽 모두 hello(`버전 64바이트 · 능력 u32…`)이고 번호가 u32다.

const HELLO: u32 = 0;
const START_ISO_STREAM: u32 = 12;
const CAP_64BIT_IDS: u32 = 1 << 5;
const VERSION: usize = 64;
/// usbredir 파서의 상한(`MAX_PACKET_SIZE`)과 같다.
const MAX_LENGTH: u32 = 128 * 1024 * 1024 + 1024;

/// 장치 연결 하나의 상태. QEMU가 바뀌어도(마이그레이션) 같은 흐름이라 이어 쓴다.
#[derive(Default)]
pub struct Filter {
    /// 장치 쪽 hello를 다 볼 때까지 모은 것
    device: Vec<u8>,
    device_caps: Option<u32>,
    client_caps: Option<u32>,
    /// 판단에 필요한 만큼 모은 지금 메시지의 앞부분
    head: Vec<u8>,
    /// 지금 메시지에서 보지 않고 넘길 바이트
    skip: usize,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// hello의 앞부분에서 능력의 첫 낱말. 모자라면 None이다.
fn caps(head: &[u8], length: usize) -> Option<u32> {
    let has = length >= VERSION + 4;
    (head.len() >= 12 + VERSION + if has { 4 } else { 0 })
        .then(|| if has { word(head, 12 + VERSION) } else { 0 })
}

impl Filter {
    /// 장치가 보낸 것
    pub fn from_device(&mut self, data: &[u8]) {
        if self.device_caps.is_some() {
            return;
        }
        let room = (12 + VERSION + 4) - self.device.len();
        self.device.extend_from_slice(&data[..room.min(data.len())]);
        if self.device.len() >= 12 {
            self.device_caps = caps(&self.device, word(&self.device, 4) as usize);
        }
    }

    /// QEMU가 보낸 것을 장치에 넘겨도 되는지. 한 번 거절하면 세션을 끝내야 한다.
    pub fn from_client(&mut self, mut data: &[u8]) -> Result<(), &'static str> {
        loop {
            let pass = self.skip.min(data.len());
            self.skip -= pass;
            data = &data[pass..];
            if data.is_empty() {
                return Ok(());
            }
            let need = self.need()?;
            if need > self.head.len() {
                let take = (need - self.head.len()).min(data.len());
                self.head.extend_from_slice(&data[..take]);
                data = &data[take..];
                if self.need()? > self.head.len() {
                    continue;
                }
            }
            self.finish()?;
        }
    }

    fn id_len(&self) -> Result<usize, &'static str> {
        let Some(client) = self.client_caps else {
            return Ok(4);
        };
        let device = (self.device_caps).ok_or("a message before the hello of the device")?;
        Ok(if client & device & CAP_64BIT_IDS != 0 {
            8
        } else {
            4
        })
    }

    /// 지금 메시지를 판단하는 데 드는 앞부분의 길이
    fn need(&self) -> Result<usize, &'static str> {
        let header = 8 + self.id_len()?;
        if self.head.len() < header {
            return Ok(header);
        }
        let (kind, length) = (word(&self.head, 0), word(&self.head, 4));
        if length > MAX_LENGTH {
            return Err("a message longer than usbredir allows");
        }
        let body = match (self.client_caps, kind) {
            (None, HELLO) if length as usize >= VERSION => (length as usize).min(VERSION + 4),
            (None, _) => return Err("no hello first"),
            (_, START_ISO_STREAM) if length == 3 => 3,
            (_, START_ISO_STREAM) => return Err("a malformed isochronous stream request"),
            _ => 0,
        };
        Ok(header + body)
    }

    /// 앞부분을 다 모은 메시지를 판단하고 나머지를 넘기게 한다.
    fn finish(&mut self) -> Result<(), &'static str> {
        let header = 8 + self.id_len()?;
        let (kind, length) = (word(&self.head, 0), word(&self.head, 4) as usize);
        if self.client_caps.is_none() {
            self.client_caps = Some(caps(&self.head, length).unwrap_or(0));
        } else if kind == START_ISO_STREAM {
            let (endpoint, transfers) = (self.head[header], self.head[header + 2]);
            if endpoint & 0x80 == 0 && transfers < 2 {
                return Err("an isochronous OUT stream with one transfer (CVE-2026-92382)");
            }
        }
        self.skip = length - (self.head.len() - header);
        self.head.clear();
        Ok(())
    }
}

/// 시험의 가짜 QEMU·장치가 쓰는 메시지
pub mod message {
    /// 능력 `caps`를 알리는 hello
    pub fn hello(caps: u32) -> Vec<u8> {
        let mut body = [0; super::VERSION].to_vec();
        body.extend(caps.to_ne_bytes());
        narrow(super::HELLO, &body)
    }

    /// 32비트 번호의 메시지
    pub fn narrow(kind: u32, body: &[u8]) -> Vec<u8> {
        let head = [kind, body.len() as u32, 0];
        [&head.map(u32::to_ne_bytes).concat(), body].concat()
    }

    /// 내용만 있는 메시지(bulk 전송의 종류)
    pub fn data(body: &[u8]) -> Vec<u8> {
        narrow(101, body)
    }
}

#[cfg(test)]
mod tests {
    use super::message::{data, hello, narrow};
    use super::*;

    fn wide(kind: u32, body: &[u8]) -> Vec<u8> {
        let mut m = narrow(kind, body);
        m.splice(12..12, [0; 4]);
        m
    }

    /// 한 번에, 그리고 한 바이트씩 넣어도 같은 답이다.
    fn verdict(device: u32, client: u32, messages: &[Vec<u8>]) -> Result<(), &'static str> {
        let all = [hello(client), messages.concat()].concat();
        let run = |size: usize| {
            let mut f = Filter::default();
            hello(device).chunks(size).for_each(|c| f.from_device(c));
            f.from_device(b"later messages do not matter");
            all.chunks(size).try_for_each(|c| f.from_client(c))
        };
        let (whole, bytes) = (run(all.len()), run(1));
        assert_eq!(whole, bytes);
        whole
    }

    #[test]
    fn only_the_dangerous_stream_request_ends_the_session() {
        let both = CAP_64BIT_IDS | 1;
        for (device, client, m) in [
            (both, both, wide as fn(u32, &[u8]) -> Vec<u8>),
            (0, both, narrow),
            (both, 0, narrow),
        ] {
            let long = m(101, &[12; 70_000]);
            let ok = [
                long.clone(),
                m(3, b""),
                m(12, &[1, 8, 4]),
                m(12, &[0x81, 8, 1]),
            ];
            assert_eq!(verdict(device, client, &ok), Ok(()));
            for bad in [m(12, &[1, 8, 1]), m(12, &[1, 8, 0]), m(12, &[1, 8, 4, 0])] {
                assert!(verdict(device, client, &[long.clone(), bad]).is_err());
            }
        }
    }

    #[test]
    fn a_stream_that_would_hide_messages_is_refused() {
        // 파서는 음수로 읽히는 길이를 건너뛰지 않아, 그대로 세면 뒤 메시지를 놓친다.
        let mut huge = data(b"");
        huge[4..8].copy_from_slice(&0x8000_0001u32.to_ne_bytes());
        assert!(verdict(0, 0, &[huge]).is_err());
        let mut f = Filter::default();
        assert!(f.from_client(&data(b"x")).is_err());
        // 장치의 능력을 알기 전의 메시지는 번호의 길이를 모른다.
        let mut f = Filter::default();
        assert_eq!(f.from_client(&hello(0)), Ok(()));
        assert!(f.from_client(&data(b"x")).is_err());
    }
}
