//! 노드에 꽂힌 USB 장치 찾기(계획 187): `{root}/sys/bus/usb/devices`를 읽는다. 쓰기는 없고, 장치에 묻지도 않는다(커널이 가진
//! 서술자만). 노드가 쓰는 장치에는 붙일 수 없는 까닭을 적는다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use orbivisor_types::usb::{MAX_DEVICES, UsbBlock, UsbClass, UsbDevice, is_id, is_port, text};

const HUB: &str = "09";
/// 장치 디렉터리에서 `block`·`net`·`tty`를 찾는 깊이(`1-1:1.0/host6/target6:0:0/6:0:0:0/block`)
const DEPTH: usize = 6;
/// 볼륨 그룹·RAID·ZFS·Ceph의 구성원임을 뜻하는 udev `ID_FS_TYPE`. 켜져 있지 않아도 노드의 저장소다.
const MEMBERS: &[&str] = &[
    "LVM2_member",
    "linux_raid_member",
    "zfs_member",
    "ceph_bluestore",
];

/// 허브를 뺀 장치들(포트 순서, [`MAX_DEVICES`]개까지)
pub fn discover(root: &Path) -> Vec<UsbDevice> {
    let base = root.join("sys/bus/usb/devices");
    let mut ports: Vec<String> = names(&base).into_iter().filter(|n| is_port(n)).collect();
    ports.sort_by_key(|p| port_key(p));
    let host = Host::read(root);
    ports
        .iter()
        .filter_map(|p| device(&host, &base.join(p), p))
        .take(MAX_DEVICES)
        .collect()
}

/// 장치 파일의 번호. 꽂을 때마다 바뀐다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbNode {
    pub bus: u16,
    pub device: u16,
}

impl UsbNode {
    pub fn path(&self) -> PathBuf {
        format!("/dev/bus/usb/{:03}/{:03}", self.bus, self.device).into()
    }

    /// `usbredirect --device`의 꼴
    pub fn address(&self) -> String {
        format!("{}-{}", self.bus, self.device)
    }
}

/// `port`에 지금 꽂힌 장치의 번호
pub fn node(root: &Path, port: &str) -> Option<UsbNode> {
    let dir = root.join("sys/bus/usb/devices").join(port);
    let number = |name| attr(&dir, name)?.parse().ok();
    Some(UsbNode {
        bus: number("busnum")?,
        device: number("devnum")?,
    })
}

/// `port`의 장치와 제조사·제품 번호가 같은 다른 장치들의 진짜 경로. usbredir 0.13의 `usbredirect --device 버스-번호`는
/// 그 장치의 제조사·제품 번호로 다시 찾아 여므로, 중계에는 이것들을 숨겨야 한다(0.15는 번호로 연다).
pub fn twins(root: &Path, port: &str) -> Vec<PathBuf> {
    let base = root.join("sys/bus/usb/devices");
    let id = |p: &str| {
        Some((
            attr(&base.join(p), "idVendor")?,
            attr(&base.join(p), "idProduct")?,
        ))
    };
    let Some(want) = id(port) else {
        return Vec::new();
    };
    names(&base)
        .iter()
        .filter(|p| *p != port && is_port(p) && id(p).as_ref() == Some(&want))
        .filter_map(|p| std::fs::canonicalize(base.join(p)).ok())
        .collect()
}

/// `1-10`이 `1-2` 뒤에 오게
fn port_key(port: &str) -> Vec<u32> {
    port.split(['-', '.'])
        .map(|n| n.parse().unwrap_or(0))
        .collect()
}

/// 노드가 쓰는 것
struct Host {
    root: PathBuf,
    /// 마운트·스왑의 장치 번호(`8:17`)와 원본 경로(`/dev/sdb1` — btrfs는 번호가 장치의 것이 아니다)
    used: BTreeSet<String>,
    /// 경로(route)나 링크 로컬이 아닌 IPv6 주소가 있는 인터페이스
    routed: BTreeSet<String>,
}

impl Host {
    fn read(root: &Path) -> Self {
        let get = |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_default();
        let mut used = BTreeSet::new();
        for line in get("proc/self/mountinfo").lines() {
            let Some((left, right)) = line.split_once(" - ") else {
                continue;
            };
            used.extend(left.split(' ').nth(2).map(str::to_string));
            used.extend(right.split(' ').nth(1).map(str::to_string));
        }
        let first = |line: &str| line.split_whitespace().next().map(str::to_string);
        used.extend(get("proc/swaps").lines().skip(1).filter_map(first));
        let mut routed: BTreeSet<String> = get("proc/net/route")
            .lines()
            .skip(1)
            .filter_map(first)
            .collect();
        for line in get("proc/net/if_inet6").lines() {
            // 주소 번호 접두사길이 범위 표시 이름. 범위 20은 링크 로컬이다(꽂기만 해도 생긴다).
            let f: Vec<&str> = line.split_whitespace().collect();
            if let [_, _, _, scope, _, name] = f[..]
                && scope != "20"
            {
                routed.insert(name.to_string());
            }
        }
        Self {
            root: root.to_path_buf(),
            used,
            routed,
        }
    }

    /// 노드가 쓰는 디스크인지(디스크나 그 파티션이 마운트·스왑·다른 장치의 아래·볼륨 그룹 따위의 구성원)
    fn uses_disk(&self, disk: &Path) -> bool {
        let parts = names(disk)
            .into_iter()
            .map(|n| disk.join(n))
            .filter(|p| p.join("partition").is_file());
        std::iter::once(disk.to_path_buf()).chain(parts).any(|d| {
            let number = attr(&d, "dev").unwrap_or_default();
            let name = d.file_name().unwrap_or_default().to_string_lossy();
            !names(&d.join("holders")).is_empty()
                || self.used.contains(&number)
                || self.used.contains(&format!("/dev/{name}"))
                || self.member(&number)
        })
    }

    fn member(&self, number: &str) -> bool {
        std::fs::read_to_string(self.root.join(format!("run/udev/data/b{number}")))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("E:ID_FS_TYPE="))
            .any(|t| MEMBERS.contains(&t))
    }

    /// 노드의 네트워크로 쓰는지(브리지·본드에 들었거나 위에 VLAN 따위가 있거나 주소·경로가 있음)
    fn uses_net(&self, net: &Path) -> bool {
        let name = net.file_name().unwrap_or_default().to_string_lossy();
        self.routed.contains(name.as_ref())
            || names(net)
                .iter()
                .any(|n| n == "master" || n.starts_with("upper_"))
    }
}

fn device(host: &Host, dir: &Path, port: &str) -> Option<UsbDevice> {
    let id = |name| attr(dir, name).filter(|v| is_id(v));
    let (vendor_id, product_id) = (id("idVendor")?, id("idProduct")?);
    let device_class = attr(dir, "bDeviceClass").unwrap_or_default();
    if device_class == HUB {
        return None;
    }
    // 인터페이스마다 (종류, 하위 종류, 프로토콜)
    let mut interfaces: Vec<[String; 3]> = names(dir)
        .iter()
        .filter(|n| n.starts_with(port) && n.contains(':'))
        .map(|n| {
            [
                "bInterfaceClass",
                "bInterfaceSubClass",
                "bInterfaceProtocol",
            ]
            .map(|a| attr(&dir.join(n), a).unwrap_or_default())
        })
        .collect();
    let has = |class: &str| device_class == class || interfaces.iter().any(|i| i[0] == class);
    let mut found = Children::default();
    children(dir, DEPTH, &mut found);
    let class = if has("08") || !found.block.is_empty() {
        UsbClass::Storage
    } else if !found.net.is_empty() {
        UsbClass::Network
    } else if found.tty {
        UsbClass::Serial
    } else if has("0b") {
        UsbClass::SmartCard
    } else if has("0e") {
        UsbClass::Video
    } else if has("01") {
        UsbClass::Audio
    } else if has("07") {
        UsbClass::Printer
    } else if has("03") {
        UsbClass::Input
    } else {
        UsbClass::Other
    };
    let smart_card = has("0b");
    // 부트 키보드(1)·마우스(2). 보안 키는 키보드로도 보이지만 스마트카드 인터페이스가 함께 있다.
    interfaces.retain(|[c, s, p]| c == "03" && s == "01" && (p == "01" || p == "02"));
    let blocked = if found.block.iter().any(|b| host.uses_disk(b)) {
        Some(UsbBlock::Disk)
    } else if found.net.iter().any(|n| host.uses_net(n)) {
        Some(UsbBlock::Network)
    } else if !interfaces.is_empty() && !smart_card {
        Some(UsbBlock::Console)
    } else {
        None
    };
    let label = |name| attr(dir, name).and_then(|v| text(&v));
    Some(UsbDevice {
        port: port.to_string(),
        vendor_id,
        product_id,
        manufacturer: label("manufacturer"),
        product: label("product"),
        serial: label("serial"),
        speed: label("speed").unwrap_or_default(),
        class,
        blocked,
    })
}

/// 장치 아래의 디스크·네트워크 인터페이스(sysfs 디렉터리)와 tty가 있는지
#[derive(Default)]
struct Children {
    block: Vec<PathBuf>,
    net: Vec<PathBuf>,
    tty: bool,
}

fn children(dir: &Path, depth: usize, out: &mut Children) {
    for name in names(dir) {
        let path = dir.join(&name);
        // 심볼릭 링크(`driver`·`subsystem`)는 장치 밖으로 나간다.
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let list = || names(&path).into_iter().map(|n| path.join(n));
        match name.as_str() {
            "block" => out.block.extend(list()),
            "net" => out.net.extend(list()),
            n if n.starts_with("tty") => out.tty = true,
            _ if depth > 0 => children(&path, depth - 1, out),
            _ => {}
        }
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// sysfs 파일 하나(장치가 준 글자는 UTF-8이 아닐 수 있다)
fn attr(dir: &Path, name: &str) -> Option<String> {
    let raw = std::fs::read(dir.join(name)).ok()?;
    Some(String::from_utf8_lossy(&raw).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(tempfile::TempDir);

    impl Tree {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn put(&self, path: &str, content: &str) {
            let p = self.0.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }

        /// 장치 하나. 진짜 sysfs처럼 `/sys/devices`에 두고 `/sys/bus/usb/devices`에서 링크로 가리킨다.
        fn device(&self, port: &str, class: &str, interfaces: &[&str]) {
            let dir = format!("sys/devices/usb1/{port}");
            for (k, v) in [
                ("idVendor", "0529\n"),
                ("idProduct", "0001\n"),
                ("speed", "480\n"),
                ("bDeviceClass", class),
                ("serial", "S1\n"),
                ("product", "Thing\u{7}\n"),
            ] {
                self.put(&format!("{dir}/{k}"), v);
            }
            for (i, triple) in interfaces.iter().enumerate() {
                let f: Vec<&str> = triple.split('/').collect();
                for (k, v) in [
                    "bInterfaceClass",
                    "bInterfaceSubClass",
                    "bInterfaceProtocol",
                ]
                .iter()
                .zip(f)
                {
                    self.put(&format!("{dir}/{port}:1.{i}/{k}"), v);
                }
            }
            let bus = self.0.path().join("sys/bus/usb/devices");
            std::fs::create_dir_all(&bus).unwrap();
            std::os::unix::fs::symlink(self.0.path().join(&dir), bus.join(port)).unwrap();
        }

        fn disk(&self, port: &str) -> String {
            self.device(port, "00", &["08/06/50"]);
            let d =
                format!("sys/devices/usb1/{port}/{port}:1.0/host6/target6:0:0/6:0:0:0/block/sdb");
            self.put(&format!("{d}/dev"), "8:16\n");
            self.put(&format!("{d}/sdb1/dev"), "8:17\n");
            self.put(&format!("{d}/sdb1/partition"), "1\n");
            d
        }

        fn net(&self, port: &str) -> String {
            self.device(port, "00", &["ff/ff/00"]);
            let d = format!("sys/devices/usb1/{port}/{port}:1.0/net/enp0s3u1");
            self.put(&format!("{d}/flags"), "0x1003\n");
            d
        }

        fn one(&self) -> UsbDevice {
            let mut list = discover(self.0.path());
            assert_eq!(list.len(), 1);
            list.remove(0)
        }
    }

    #[test]
    fn twins_are_the_other_devices_of_the_same_model() {
        let t = Tree::new();
        for port in ["1-1", "1-2", "1-3.1"] {
            t.device(port, "00", &["ff/ff/00"]);
        }
        t.device("1-4", "00", &["ff/ff/00"]);
        t.put("sys/devices/usb1/1-4/idProduct", "0002\n");
        let root = t.0.path().canonicalize().unwrap();
        let mut got = twins(&root, "1-2");
        got.sort();
        assert_eq!(
            got,
            ["1-1", "1-3.1"].map(|p| root.join("sys/devices/usb1").join(p))
        );
        assert!(twins(&root, "1-4").is_empty());
        assert!(twins(&root, "1-9").is_empty());
    }

    #[test]
    fn lists_devices_without_hubs_in_port_order() {
        let t = Tree::new();
        assert_eq!(discover(t.0.path()), []);
        t.device("1-10", "00", &["ff/00/00"]);
        t.device("1-2", "00", &["0b/00/00"]);
        t.device("1-3", "09", &["09/00/00"]);
        t.device("1-3.1", "00", &["03/00/00"]);
        let list = discover(t.0.path());
        let seen: Vec<_> = list
            .iter()
            .map(|d| (d.port.as_str(), d.class, d.blocked))
            .collect();
        assert_eq!(
            seen,
            [
                ("1-2", UsbClass::SmartCard, None),
                ("1-3.1", UsbClass::Input, None),
                ("1-10", UsbClass::Other, None),
            ]
        );
        assert_eq!(list[0].product.as_deref(), Some("Thing"));
        assert_eq!(
            (list[0].speed.as_str(), list[0].manufacturer.as_ref()),
            ("480", None)
        );
    }

    #[test]
    fn blocks_the_keyboard_and_mouse_but_not_a_security_key() {
        for (interfaces, blocked) in [
            (&["03/01/01"][..], Some(UsbBlock::Console)),
            (&["03/00/00", "03/01/02"], Some(UsbBlock::Console)),
            (&["03/01/01", "03/00/00", "0b/00/00"], None),
        ] {
            let t = Tree::new();
            t.device("1-1", "00", interfaces);
            assert_eq!(t.one().blocked, blocked, "{interfaces:?}");
        }
    }

    #[test]
    fn blocks_a_disk_the_node_uses() {
        let mount = |dev: &str, source: &str| {
            format!("22 1 {dev} / /mnt rw,relatime shared:1 - xfs {source} rw\n")
        };
        type Use<'a> = &'a dyn Fn(&Tree, &str);
        let cases: [(&str, Use, bool); 8] = [
            ("idle", &|_, _| {}, false),
            (
                "other mount",
                &|t, _| t.put("proc/self/mountinfo", &mount("8:1", "/dev/sda1")),
                false,
            ),
            (
                "mounted",
                &|t, _| t.put("proc/self/mountinfo", &mount("8:17", "/dev/x")),
                true,
            ),
            (
                "btrfs",
                &|t, _| t.put("proc/self/mountinfo", &mount("0:45", "/dev/sdb1")),
                true,
            ),
            (
                "swap",
                &|t, _| t.put("proc/swaps", "Filename Type\n/dev/sdb1 partition 1 0 -2\n"),
                true,
            ),
            (
                "holder",
                &|t, d| t.put(&format!("{d}/sdb1/holders/dm-3/x"), ""),
                true,
            ),
            (
                "lvm",
                &|t, _| t.put("run/udev/data/b8:16", "E:ID_FS_TYPE=LVM2_member\n"),
                true,
            ),
            (
                "ext4",
                &|t, _| t.put("run/udev/data/b8:17", "E:ID_FS_TYPE=ext4\n"),
                false,
            ),
        ];
        for (name, set, blocked) in cases {
            let t = Tree::new();
            let dir = t.disk("1-1");
            set(&t, &dir);
            let d = t.one();
            assert_eq!(d.class, UsbClass::Storage);
            assert_eq!(d.blocked, blocked.then_some(UsbBlock::Disk), "{name}");
        }
    }

    #[test]
    fn blocks_an_adapter_the_node_uses() {
        let v6 = |scope: &str| format!("fe80000000000000 05 40 {scope} 80 enp0s3u1\n");
        type Use<'a> = &'a dyn Fn(&Tree, &str);
        let cases: [(&str, Use, bool); 6] = [
            ("idle", &|_, _| {}, false),
            (
                "link local",
                &|t, _| t.put("proc/net/if_inet6", &v6("20")),
                false,
            ),
            (
                "global",
                &|t, _| t.put("proc/net/if_inet6", &v6("00")),
                true,
            ),
            (
                "route",
                &|t, _| t.put("proc/net/route", "Iface Destination\nenp0s3u1 0002A8C0\n"),
                true,
            ),
            ("bridge", &|t, d| t.put(&format!("{d}/master/x"), ""), true),
            ("vlan", &|t, d| t.put(&format!("{d}/upper_v10/x"), ""), true),
        ];
        for (name, set, blocked) in cases {
            let t = Tree::new();
            let dir = t.net("1-1");
            set(&t, &dir);
            let d = t.one();
            assert_eq!(d.class, UsbClass::Network);
            assert_eq!(d.blocked, blocked.then_some(UsbBlock::Network), "{name}");
        }
    }
}
