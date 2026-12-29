//! 노드에 꽂힌 USB 장치와 VM에 붙이기(계획 187, 기능 `usb-redirect`). 노드는 찾은 장치를 `NodeStatus.usb`에 적고, VM은
//! [`VmUsb`]로 장치 하나를 가리킨다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 노드 하나가 알리는 장치 수의 상한
pub const MAX_DEVICES: usize = 64;
/// VM 하나에 붙이는 장치 수의 상한: 컨트롤러 포트 넷 가운데 둘은 화면 입력 장치가 쓴다. 넘으면 QEMU가 12 Mbit/s 허브를 끼운다.
pub const MAX_PER_VM: usize = 2;
/// 장치가 준 글자 칸(제조사·이름·일련번호)의 상한(글자 수)
pub const MAX_TEXT: usize = 64;

/// 노드에 꽂힌 USB 장치 하나. 글자 칸은 장치가 준 값이라 제어 문자를 지우고 자른다([`text`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsbDevice {
    /// 꽂힌 자리(`1-2.3` — 버스와 포트 길)
    pub port: String,
    /// 제조사 번호(16진 네 자리, 소문자)
    pub vendor_id: String,
    /// 제품 번호(16진 네 자리, 소문자)
    pub product_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub serial: Option<String>,
    /// 속도(Mbit/s, 커널이 적은 그대로 — `1.5`, `480`)
    pub speed: String,
    pub class: UsbClass,
    /// VM에 붙일 수 없는 까닭. 없으면 붙일 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub blocked: Option<UsbBlock>,
}

/// 장치의 종류(화면의 아이콘·이름)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UsbClass {
    Storage,
    Network,
    Serial,
    SmartCard,
    Video,
    Audio,
    Printer,
    Input,
    Other,
}

/// 붙일 수 없는 까닭: 노드가 쓰고 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UsbBlock {
    /// 노드의 키보드·마우스
    Console,
    /// 노드가 마운트했거나 볼륨 그룹·RAID·ZFS로 쓰는 디스크
    Disk,
    /// 노드의 네트워크로 쓰는 어댑터
    Network,
    /// 노드에 장치를 여는 프로그램(`usbredirect`)이 없다
    Unsupported,
}

impl std::fmt::Display for UsbBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Console => "it is the keyboard or mouse of the node",
            Self::Disk => "the node uses the disk",
            Self::Network => "the node uses the network adapter",
            Self::Unsupported => "the node does not have the usbredirect program",
        })
    }
}

/// VM에 붙일 장치 하나. 일련번호가 있으면 일련번호로(다른 포트에 꽂아도 따라간다), 없으면 포트로 가리킨다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmUsb {
    /// 장치가 꽂힌 노드
    pub node: Uuid,
    pub vendor_id: String,
    pub product_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub port: Option<String>,
}

/// 켜진 VM의 USB 자리 하나가 이어졌는지. VM을 돌리는 노드가 바뀔 때만 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmUsbStatus {
    pub state: UsbState,
    /// 이어지지 않은 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UsbState {
    Connected,
    /// 장치는 있으나 아직 잇지 못했다(다시 해 본다).
    Waiting,
    /// 장치가 꽂혀 있지 않거나 그 노드가 꺼져 있다.
    Missing,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UsbError {
    #[error("{0:?} is not a USB id (four lowercase hex digits)")]
    Id(String),
    #[error("give either the serial number or the port of a USB device, not both")]
    Which,
    #[error("the serial number of a USB device must be 1-{MAX_TEXT} printable characters")]
    Serial,
    #[error(
        "a VM can use at most {0} USB devices (the console and USB CD-ROM drives take the other ports)"
    )]
    TooMany(usize),
    #[error("the same USB device is given twice")]
    Twice,
    #[error("{0:?} is not a USB port (for example 1-2 or 1-2.3)")]
    Port(String),
}

impl VmUsb {
    /// 형식만 본다(장치가 있는지는 API가 본다).
    pub fn validate(&self) -> Result<(), UsbError> {
        for id in [&self.vendor_id, &self.product_id] {
            if !is_id(id) {
                return Err(UsbError::Id(id.clone()));
            }
        }
        match (&self.serial, &self.port) {
            (Some(s), None) if text(s).as_ref() == Some(s) => Ok(()),
            (Some(_), None) => Err(UsbError::Serial),
            (None, Some(p)) if is_port(p) => Ok(()),
            (None, Some(p)) => Err(UsbError::Port(p.clone())),
            _ => Err(UsbError::Which),
        }
    }

    /// `devices`(장치 노드의 목록)에서 이 장치. 같은 번호·일련번호가 둘이면 어느 것인지 알 수 없어 없다고 본다.
    pub fn find<'a>(&self, devices: &'a [UsbDevice]) -> Option<&'a UsbDevice> {
        let mut found = devices.iter().filter(|d| self.matches(d));
        found.next().filter(|_| found.next().is_none())
    }

    /// `device`가 적힌 번호·일련번호(또는 포트)의 장치인지. 같은 장치가 둘이면 둘 다 맞다.
    pub fn matches(&self, device: &UsbDevice) -> bool {
        device.vendor_id == self.vendor_id
            && device.product_id == self.product_id
            && match (&self.serial, &self.port) {
                (Some(s), _) => device.serial.as_ref() == Some(s),
                (None, Some(p)) => device.port == *p,
                (None, None) => false,
            }
    }

    /// `device`를 가리키는 값: 그 노드에서 하나뿐인 일련번호면 일련번호, 아니면 포트
    pub fn of(node: Uuid, device: &UsbDevice, devices: &[UsbDevice]) -> Self {
        let by_serial = Self {
            node,
            vendor_id: device.vendor_id.clone(),
            product_id: device.product_id.clone(),
            serial: device.serial.clone(),
            port: None,
        };
        if by_serial.find(devices) == Some(device) {
            return by_serial;
        }
        Self {
            serial: None,
            port: Some(device.port.clone()),
            ..by_serial
        }
    }
}

/// VM의 USB 목록의 형식. `media`: 켤 때 USB로 다는 CD 수
pub fn validate(list: &[VmUsb], media: usize) -> Result<(), UsbError> {
    if list.is_empty() {
        return Ok(());
    }
    let room = MAX_PER_VM.saturating_sub(media);
    if list.len() > room {
        return Err(UsbError::TooMany(room));
    }
    for (i, u) in list.iter().enumerate() {
        u.validate()?;
        if list[..i].contains(u) {
            return Err(UsbError::Twice);
        }
    }
    Ok(())
}

/// USB 번호(16진 네 자리, 소문자)인지
pub fn is_id(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 꽂힌 자리(`버스-포트[.포트…]`)인지. sysfs 경로에 이어 붙이므로 숫자와 구분자만 받는다.
pub fn is_port(s: &str) -> bool {
    let number = |n: &str| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
    s.split_once('-').is_some_and(|(bus, path)| {
        number(bus) && path.split('.').count() <= 7 && path.split('.').all(number)
    })
}

/// 장치가 준 글자를 다듬는다: 제어 문자를 지우고 양끝 공백을 떼고 [`MAX_TEXT`] 글자로 자른다. 남는 것이 없으면 None.
pub fn text(raw: &str) -> Option<String> {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let cut: String = clean.trim().chars().take(MAX_TEXT).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(port: &str, serial: Option<&str>) -> UsbDevice {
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

    #[test]
    fn points_by_serial_when_unique_else_by_port() {
        let n = Uuid::from_u128(1);
        let list = [
            device("1-1", Some("A")),
            device("1-2", Some("B")),
            device("1-3", Some("B")),
            device("1-4", None),
        ];
        let of = |i: usize| VmUsb::of(n, &list[i], &list);
        assert_eq!((of(0).serial.as_deref(), of(0).port), (Some("A"), None));
        assert_eq!((of(1).serial, of(1).port.as_deref()), (None, Some("1-2")));
        assert_eq!((of(3).serial, of(3).port.as_deref()), (None, Some("1-4")));
        for (i, d) in list.iter().enumerate() {
            assert_eq!(of(i).validate(), Ok(()));
            assert_eq!(of(i).find(&list), Some(d));
        }
        // 다른 포트로 옮겨 꽂아도 일련번호를 따라간다. 같은 일련번호가 하나 더 꽂히면 고르지 않는다.
        assert_eq!(of(0).find(&[device("2-7", Some("A"))]).unwrap().port, "2-7");
        assert_eq!(
            of(0).find(&[device("1-1", Some("A")), device("1-9", Some("A"))]),
            None
        );
        // 같은 포트에 다른 제품이 꽂히면 아니다.
        let mut other = device("1-4", None);
        other.product_id = "0002".into();
        assert_eq!(of(3).find(&[other]), None);
    }

    #[test]
    fn rejects_bad_references() {
        let good = VmUsb::of(Uuid::nil(), &device("1-2.3", None), &[]);
        let with = |f: &dyn Fn(&mut VmUsb)| {
            let mut u = good.clone();
            f(&mut u);
            u.validate()
        };
        assert_eq!(good.validate(), Ok(()));
        assert_eq!(
            with(&|u| u.vendor_id = "052G".into()),
            Err(UsbError::Id("052G".into()))
        );
        assert_eq!(
            with(&|u| u.product_id = "AB12".into()),
            Err(UsbError::Id("AB12".into()))
        );
        assert_eq!(with(&|u| u.serial = Some("x".into())), Err(UsbError::Which));
        assert_eq!(with(&|u| u.port = None), Err(UsbError::Which));
        for p in [
            "",
            "1",
            "1-",
            "-1",
            "1-2.",
            "../1-2",
            "1-2/x",
            "1-a",
            "1-1.1.1.1.1.1.1.1",
            "1-2:1.0",
        ] {
            assert_eq!(
                with(&|u| u.port = Some(p.into())),
                Err(UsbError::Port(p.into())),
                "{p}"
            );
        }
        for s in ["", " a", "a\nb", &"x".repeat(MAX_TEXT + 1)] {
            let r = with(&|u| (u.port, u.serial) = (None, Some(s.into())));
            assert_eq!(r, Err(UsbError::Serial), "{s:?}");
        }
    }

    #[test]
    fn a_vm_takes_as_many_as_there_are_ports() {
        let u = |port: &str| VmUsb::of(Uuid::nil(), &device(port, None), &[]);
        assert_eq!(validate(&[u("1-1"), u("1-2")], 0), Ok(()));
        assert_eq!(
            validate(&[u("1-1"), u("1-2"), u("1-3")], 0),
            Err(UsbError::TooMany(2))
        );
        assert_eq!(
            validate(&[u("1-1"), u("1-2")], 1),
            Err(UsbError::TooMany(1))
        );
        assert_eq!(validate(&[u("1-1"), u("1-1")], 0), Err(UsbError::Twice));
        assert_eq!(validate(&[], 5), Ok(()));
    }

    #[test]
    fn cleans_text_from_the_device() {
        assert_eq!(text(" HASP\u{7}\n 3 "), Some("HASP 3".into()));
        assert_eq!(text("\0\n "), None);
        assert_eq!(text(&"가".repeat(100)).unwrap().chars().count(), MAX_TEXT);
    }
}
