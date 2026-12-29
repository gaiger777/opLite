//! 가짜 USB 장치(계획 187): 진짜 중계(`Relay`)를 이 프로세스에서 돌리고, `usbredirect` 대신 시험이 듣는 주소에 붙인다.

use std::os::fd::OwnedFd;
use std::sync::Mutex;
use std::time::Duration;

use orbivisor_api::usb_agent::UsbHost;
use orbivisor_cluster::Cluster;
use orbivisor_driver::usb_filter::message::hello;
use orbivisor_driver::usb_relay::{Relay, Reply, Request, ask};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::usb::{UsbClass, UsbDevice, VmUsb};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

use super::WAIT;

/// 포트 `1-2`에 꽂힌 장치 하나
pub struct FakeUsbHost {
    dir: tempfile::TempDir,
    listener: TcpListener,
    relay: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// 켠 중계 수(끄면 0)
    starts: Mutex<u32>,
}

impl FakeUsbHost {
    pub async fn new() -> Self {
        // 유닉스 소켓 경로 길이 한도(macOS 104바이트) 안의 짧은 자리
        let dir = tempfile::Builder::new().prefix("ousb").tempdir_in("/tmp");
        Self {
            dir: dir.unwrap(),
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            relay: Mutex::default(),
            starts: Mutex::default(),
        }
    }

    /// 중계가 장치를 열면 그 연결(hello를 보낸 뒤)
    pub async fn opened(&self) -> TcpStream {
        let accept = tokio::time::timeout(WAIT, self.listener.accept()).await;
        let mut dev = accept.expect("the device was never opened").unwrap().0;
        dev.write_all(&hello(0)).await.unwrap();
        dev
    }

    /// 장치를 연 횟수: 켠 중계와, 받지 않고 남은 연결(중계가 장치를 다시 열었다)
    pub fn opens(&self) -> u32 {
        let mut again = 0;
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        while self.listener.poll_accept(&mut cx).is_ready() {
            again += 1;
        }
        *self.starts.lock().unwrap() + again
    }
}

#[async_trait::async_trait]
impl UsbHost for FakeUsbHost {
    async fn start(&self, _want: &VmUsb) -> Result<String, String> {
        let control = self.dir.path().join("1-2");
        {
            let mut relay = self.relay.lock().unwrap();
            if relay.as_ref().is_none_or(|r| r.is_finished()) {
                let _ = std::fs::remove_file(&control);
                let r = Relay {
                    device: "001-002".into(),
                    command: vec!["sleep".into(), "60".into()],
                    address: self.listener.local_addr().unwrap(),
                    control: control.clone(),
                };
                *relay = Some(tokio::spawn(async move {
                    let _ = r.run().await;
                }));
                *self.starts.lock().unwrap() += 1;
            }
        }
        while !control.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok("1-2".into())
    }

    async fn stop(&self, port: &str) {
        if let Some(r) = self.relay.lock().unwrap().take() {
            r.abort();
        }
        let _ = std::fs::remove_file(self.dir.path().join(port));
        *self.starts.lock().unwrap() = 0;
    }

    fn relays(&self) -> Vec<String> {
        let on = self.relay.lock().unwrap().is_some();
        on.then(|| "1-2".to_string()).into_iter().collect()
    }

    async fn ask(
        &self,
        port: &str,
        request: Request,
        client: Option<OwnedFd>,
    ) -> Result<Reply, String> {
        let r = ask(&self.dir.path().join(port), request, client).await;
        r.map_err(|e| e.to_string())
    }
}

pub fn device(port: &str, serial: Option<&str>) -> UsbDevice {
    UsbDevice {
        port: port.into(),
        vendor_id: "0529".into(),
        product_id: "0001".into(),
        manufacturer: None,
        product: Some("HASP".into()),
        serial: serial.map(Into::into),
        speed: "12".into(),
        class: UsbClass::Other,
        blocked: None,
    }
}

/// 노드 `node`의 기록에 꽂힌 장치를 적는다.
pub async fn plug(cluster: &Cluster, node: Uuid, devices: &[UsbDevice]) {
    let mut status = cluster.get::<NodeSpec>(node).unwrap().unwrap().status;
    status.usb = devices.to_vec();
    cluster
        .update_status::<NodeSpec>(node, &status)
        .await
        .unwrap();
}
