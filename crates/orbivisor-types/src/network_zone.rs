//! 네트워크 영역(계획 107 §2): 네트워크가 "어디에 어떻게 펼쳐지나"를 묶는 클러스터 전체 리소스. 커널 `bridge`(노드의
//! Linux 브리지, VLAN 태그)·커널 `vxlan`(노드 사이 터널)·OVN `overlay`(Geneve)·OVN `physnet`(물리망). 네트워크 스펙에는
//! 영역 칸이 없고 뒷받침 칸에서 셈한다([`NetworkSpec::zone_key`]) — 영역은 이름·설명·기본 MTU·태그 범위만 든 표시·기본값
//! 리소스다.

use serde::{Deserialize, Serialize};

use crate::evpn::{EvpnError, EvpnFabric};
use crate::network::{NetworkError, NetworkSpec, Provider, SdnNet, Vxlan, check_bridge};
use crate::resource::{Kind, Resource, ResourceSpec};

pub type NetworkZone = Resource<NetworkZoneSpec, NetworkZoneStatus>;

/// 영역 설명의 길이 상한(글자)
pub const MAX_ZONE_DESCRIPTION: usize = 200;

/// VLAN 태그 상한(bridge·physnet 영역)
pub const MAX_VLAN: u32 = 4094;

/// VNI 상한(vxlan 영역)
pub const MAX_VNI: u32 = 16_777_215;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NetworkZoneSpec {
    /// 영역의 뒷받침. 만든 뒤 바꿀 수 없다.
    pub backing: ZoneBacking,
    /// 200자 이하
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub description: String,
    /// 새 네트워크의 기본 MTU(vxlan·overlay만, 1280~9000). 없으면 종류 기본(1450·1442)이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mtu: Option<u16>,
    /// 태그를 자동으로 고를 범위(bridge·physnet은 VLAN 1~4094, vxlan·evpn은 VNI 1~16777215). 없으면 종류 전체다. evpn 영역에는
    /// 반드시 있어야 하고, 밖의 VNI로는 네트워크를 만들지 못한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub tags: Option<TagRange>,
    /// 물리망과 잇는 방법(계획 185). evpn 영역에만, 반드시.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub evpn: Option<EvpnFabric>,
}

/// 영역의 뒷받침(`kind`로 가름)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ZoneBacking {
    /// 노드마다 같은 이름의 Linux 브리지(예: `vmbr0`)
    Bridge { bridge: String },
    /// 커널 VXLAN(모든 노드)
    Vxlan {},
    /// 커널 VXLAN을 BGP EVPN으로 클러스터 밖까지 늘린 것(모든 노드, 계획 185)
    Evpn {},
    /// OVN Geneve 오버레이
    Overlay {},
    /// OVN 물리망(노드 physnet 매핑은 `NodeSpec.sdn.physnets`)
    Physnet { physnet: String },
}

/// 태그 범위(양 끝 포함)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TagRange {
    pub start: u32,
    pub end: u32,
}

impl TagRange {
    pub fn contains(&self, tag: u32) -> bool {
        (self.start..=self.end).contains(&tag)
    }
}

/// 지금은 칸이 없다(노드 준비·네트워크 수는 API가 노드 상태에서 셈해 보인다 — 설계 §2.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NetworkZoneStatus {}

impl ResourceSpec for NetworkZoneSpec {
    const KIND: Kind = Kind::NetworkZone;
    type Status = NetworkZoneStatus;
}

impl NetworkZoneSpec {
    pub fn validate(&self) -> Result<(), ZoneError> {
        match &self.backing {
            ZoneBacking::Bridge { bridge } => check_bridge(bridge)?,
            ZoneBacking::Physnet { physnet } => Provider {
                physnet: physnet.clone(),
                vlan: None,
            }
            .validate()?,
            ZoneBacking::Vxlan {} | ZoneBacking::Evpn {} | ZoneBacking::Overlay {} => {}
        }
        if let Some(mtu) = self.mtu {
            if !matches!(
                self.backing,
                ZoneBacking::Vxlan {} | ZoneBacking::Evpn {} | ZoneBacking::Overlay {}
            ) {
                return Err(ZoneError::MtuNotAllowed);
            }
            if !(1280..=9000).contains(&mtu) {
                return Err(ZoneError::BadMtu(mtu));
            }
        }
        if let Some(tags) = self.tags {
            let max = self.backing.max_tag().ok_or(ZoneError::TagsNotAllowed)?;
            if tags.start < 1 || tags.end > max || tags.start > tags.end {
                return Err(ZoneError::BadTagRange {
                    start: tags.start,
                    end: tags.end,
                    max,
                });
            }
        }
        match (&self.backing, &self.evpn) {
            (ZoneBacking::Evpn {}, Some(fabric)) => {
                fabric.validate()?;
                self.tags.ok_or(EvpnError::NoTags)?;
            }
            (ZoneBacking::Evpn {}, None) | (_, Some(_)) => {
                return Err(EvpnError::Settings.into());
            }
            (_, None) => {}
        }
        if self.description.chars().count() > MAX_ZONE_DESCRIPTION {
            return Err(ZoneError::LongDescription);
        }
        Ok(())
    }
}

impl ZoneBacking {
    /// 클러스터에서 하나뿐이어야 하는 열쇠(Raft 겹침 `zone-backing`): `bridge/<bridge>`·`vxlan`·`evpn`·`overlay`·
    /// `physnet/<physnet>`. 같은 뒷받침의 네트워크는 [`NetworkSpec::zone_key`]가 같은 값이다.
    pub fn key(&self) -> String {
        match self {
            ZoneBacking::Bridge { bridge } => format!("bridge/{bridge}"),
            ZoneBacking::Vxlan {} => "vxlan".into(),
            ZoneBacking::Evpn {} => "evpn".into(),
            ZoneBacking::Overlay {} => "overlay".into(),
            ZoneBacking::Physnet { physnet } => format!("physnet/{physnet}"),
        }
    }

    /// 리더가 저절로 만드는 영역의 이름(설계 §2.3): `bridge-<bridge>`·`vxlan`·`overlay`·`physnet-<physnet>`. 리소스 이름
    /// 규칙에 맞게 브리지 이름의 대문자는 소문자로, 영문·숫자·`-` 밖의 글자는 `-`로 바꾸고 끝의 `-`는 뗀다.
    pub fn auto_name(&self) -> String {
        let name = match self {
            ZoneBacking::Bridge { bridge } => format!("bridge-{bridge}"),
            ZoneBacking::Vxlan {} => "vxlan".into(),
            ZoneBacking::Evpn {} => "evpn".into(),
            ZoneBacking::Overlay {} => "overlay".into(),
            ZoneBacking::Physnet { physnet } => format!("physnet-{physnet}"),
        };
        let name: String = name
            .chars()
            .map(|c| match c.to_ascii_lowercase() {
                c @ ('a'..='z' | '0'..='9' | '-') => c,
                _ => '-',
            })
            .collect();
        name.trim_end_matches('-').to_string()
    }

    /// 이 종류의 태그 상한(VLAN 4094·VNI 16777215). overlay는 태그가 없다.
    pub fn max_tag(&self) -> Option<u32> {
        match self {
            ZoneBacking::Bridge { .. } | ZoneBacking::Physnet { .. } => Some(MAX_VLAN),
            ZoneBacking::Vxlan {} | ZoneBacking::Evpn {} => Some(MAX_VNI),
            ZoneBacking::Overlay {} => None,
        }
    }

    /// 영역 + 태그를 지금 꼴의 네트워크 스펙(뒷받침 칸만 — MTU·서브넷·폴더는 부르는 쪽이 채운다)으로 펼친다(설계 §3):
    /// bridge → `bridge`+`vlan`, vxlan → `vxlan{vni}`, overlay → `sdn{}`, physnet → `sdn{provider{physnet, vlan}}`.
    /// 태그 없는 bridge·physnet은 태그 없음(flat)이고, vxlan은 VNI가 있어야 한다(자동 고르기는 API가 한다). overlay에
    /// 태그는 받지 않는다.
    pub fn expand(&self, tag: Option<u32>) -> Result<NetworkSpec, ZoneError> {
        if let Some(tag) = tag {
            let max = self.max_tag().ok_or(ZoneError::TagWithOverlay)?;
            if !(1..=max).contains(&tag) {
                return Err(ZoneError::BadTag(tag, max));
            }
        }
        // 위에서 범위를 보았으므로 VLAN은 u16에 든다.
        let vlan = tag.map(|t| t as u16);
        let spec = NetworkSpec {
            bridge: None,
            vlan: None,
            vxlan: None,
            sdn: None,
            mtu: None,
            subnets: Vec::new(),
            folder: None,
        };
        Ok(match self {
            ZoneBacking::Bridge { bridge } => NetworkSpec {
                bridge: Some(bridge.clone()),
                vlan,
                ..spec
            },
            ZoneBacking::Vxlan {} | ZoneBacking::Evpn {} => NetworkSpec {
                vxlan: Some(Vxlan {
                    vni: tag.ok_or(ZoneError::VniRequired)?,
                    evpn: matches!(self, ZoneBacking::Evpn {}),
                }),
                ..spec
            },
            ZoneBacking::Overlay {} => NetworkSpec {
                sdn: Some(SdnNet::default()),
                ..spec
            },
            ZoneBacking::Physnet { physnet } => NetworkSpec {
                sdn: Some(SdnNet {
                    provider: Some(Provider {
                        physnet: physnet.clone(),
                        vlan,
                    }),
                }),
                ..spec
            },
        })
    }
}

impl NetworkSpec {
    /// 이 네트워크의 영역 뒷받침(설계 §2.2 — 저장하지 않고 뒷받침 칸에서 셈한다). 종류 칸이 없으면(검증 전) None이다.
    pub fn zone_backing(&self) -> Option<ZoneBacking> {
        match (&self.bridge, &self.vxlan, &self.sdn) {
            (Some(bridge), _, _) => Some(ZoneBacking::Bridge {
                bridge: bridge.clone(),
            }),
            (None, Some(v), _) if v.evpn => Some(ZoneBacking::Evpn {}),
            (None, Some(_), _) => Some(ZoneBacking::Vxlan {}),
            (None, None, Some(sdn)) => Some(match &sdn.provider {
                Some(p) => ZoneBacking::Physnet {
                    physnet: p.physnet.clone(),
                },
                None => ZoneBacking::Overlay {},
            }),
            (None, None, None) => None,
        }
    }

    /// 이 네트워크가 드는 영역의 열쇠([`ZoneBacking::key`]). 종류 칸이 없으면 빈 문자열이다.
    pub fn zone_key(&self) -> String {
        self.zone_backing().map(|b| b.key()).unwrap_or_default()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ZoneError {
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error(transparent)]
    Evpn(#[from] EvpnError),
    #[error("mtu can only be set on a vxlan, evpn or overlay zone")]
    MtuNotAllowed,
    #[error("invalid MTU {0}: use 1280-9000")]
    BadMtu(u16),
    #[error("an overlay zone has no tags; remove tags")]
    TagsNotAllowed,
    #[error("invalid tag range {start}-{end}: use 1-{max} with start <= end")]
    BadTagRange { start: u32, end: u32, max: u32 },
    #[error("description must be at most {MAX_ZONE_DESCRIPTION} characters")]
    LongDescription,
    #[error("a network in an overlay zone has no tag")]
    TagWithOverlay,
    #[error("invalid tag {0}: use 1-{1}")]
    BadTag(u32, u32),
    #[error("a network in a vxlan or evpn zone needs a VNI (tag)")]
    VniRequired,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn zone(v: serde_json::Value) -> NetworkZoneSpec {
        serde_json::from_value(v).unwrap()
    }

    fn bridge(b: &str) -> ZoneBacking {
        ZoneBacking::Bridge { bridge: b.into() }
    }

    fn physnet(p: &str) -> ZoneBacking {
        ZoneBacking::Physnet { physnet: p.into() }
    }

    fn plain(backing: ZoneBacking) -> NetworkZoneSpec {
        NetworkZoneSpec {
            backing,
            description: String::new(),
            mtu: None,
            tags: None,
            evpn: None,
        }
    }

    #[test]
    fn round_trips_the_four_kinds_without_empty_fields() {
        for text in [
            r#"{"backing":{"kind":"bridge","bridge":"vmbr0"}}"#,
            r#"{"backing":{"kind":"vxlan"}}"#,
            r#"{"backing":{"kind":"overlay"}}"#,
            r#"{"backing":{"kind":"physnet","physnet":"ext"}}"#,
            r#"{"backing":{"kind":"vxlan"},"description":"tenant","mtu":1400,"tags":{"start":1000,"end":1999}}"#,
        ] {
            let s: NetworkZoneSpec = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_string(&s).unwrap(), text);
        }
        assert_eq!(
            zone(json!({ "backing": { "kind": "physnet", "physnet": "ext" } })).backing,
            physnet("ext")
        );
        for bad in [
            json!({ "backing": { "kind": "vlan" } }),
            json!({ "backing": { "kind": "bridge" } }),
            json!({ "backing": { "kind": "vxlan", "bridge": "vmbr0" } }),
            json!({ "backing": { "kind": "vxlan" }, "x": 1 }),
            json!({ "backing": { "kind": "vxlan" }, "tags": { "start": 1 } }),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<NetworkZoneSpec>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        assert_eq!(NetworkZoneSpec::KIND.as_str(), "network-zone");
    }

    #[test]
    fn validates_zones() {
        let ok = [
            plain(bridge("vmbr0")),
            plain(ZoneBacking::Vxlan {}),
            plain(ZoneBacking::Overlay {}),
            plain(physnet("ext")),
            NetworkZoneSpec {
                mtu: Some(1280),
                tags: Some(TagRange {
                    start: 1,
                    end: MAX_VNI,
                }),
                ..plain(ZoneBacking::Vxlan {})
            },
            NetworkZoneSpec {
                mtu: Some(9000),
                ..plain(ZoneBacking::Overlay {})
            },
            NetworkZoneSpec {
                tags: Some(TagRange {
                    start: 100,
                    end: 100,
                }),
                ..plain(bridge("vmbr0"))
            },
            NetworkZoneSpec {
                tags: Some(TagRange {
                    start: 1,
                    end: 4094,
                }),
                description: "x".repeat(200),
                ..plain(physnet("ext"))
            },
        ];
        for z in ok {
            assert_eq!(z.validate(), Ok(()), "{z:?}");
        }
        let range = |start, end| Some(TagRange { start, end });
        let cases = [
            (
                plain(bridge("a/b")),
                ZoneError::Network(NetworkError::BadBridge("a/b".into())),
            ),
            (
                plain(bridge("oplv10")),
                ZoneError::Network(NetworkError::ReservedBridge("oplv10".into())),
            ),
            (
                plain(bridge("br-int")),
                ZoneError::Network(NetworkError::OvnBridge),
            ),
            (
                plain(physnet("Ext")),
                ZoneError::Network(NetworkError::BadPhysnet("Ext".into())),
            ),
            (
                NetworkZoneSpec {
                    mtu: Some(1400),
                    ..plain(bridge("vmbr0"))
                },
                ZoneError::MtuNotAllowed,
            ),
            (
                NetworkZoneSpec {
                    mtu: Some(1500),
                    ..plain(physnet("ext"))
                },
                ZoneError::MtuNotAllowed,
            ),
            (
                NetworkZoneSpec {
                    mtu: Some(1279),
                    ..plain(ZoneBacking::Vxlan {})
                },
                ZoneError::BadMtu(1279),
            ),
            (
                NetworkZoneSpec {
                    mtu: Some(9001),
                    ..plain(ZoneBacking::Overlay {})
                },
                ZoneError::BadMtu(9001),
            ),
            (
                NetworkZoneSpec {
                    tags: range(1, 10),
                    ..plain(ZoneBacking::Overlay {})
                },
                ZoneError::TagsNotAllowed,
            ),
            (
                NetworkZoneSpec {
                    tags: range(0, 10),
                    ..plain(bridge("vmbr0"))
                },
                ZoneError::BadTagRange {
                    start: 0,
                    end: 10,
                    max: MAX_VLAN,
                },
            ),
            (
                NetworkZoneSpec {
                    tags: range(10, 4095),
                    ..plain(physnet("ext"))
                },
                ZoneError::BadTagRange {
                    start: 10,
                    end: 4095,
                    max: MAX_VLAN,
                },
            ),
            (
                NetworkZoneSpec {
                    tags: range(20, 10),
                    ..plain(ZoneBacking::Vxlan {})
                },
                ZoneError::BadTagRange {
                    start: 20,
                    end: 10,
                    max: MAX_VNI,
                },
            ),
            (
                NetworkZoneSpec {
                    tags: range(1, MAX_VNI + 1),
                    ..plain(ZoneBacking::Vxlan {})
                },
                ZoneError::BadTagRange {
                    start: 1,
                    end: MAX_VNI + 1,
                    max: MAX_VNI,
                },
            ),
            (
                NetworkZoneSpec {
                    description: "x".repeat(201),
                    ..plain(ZoneBacking::Vxlan {})
                },
                ZoneError::LongDescription,
            ),
        ];
        for (z, err) in cases {
            assert_eq!(z.validate(), Err(err), "{z:?}");
        }
        assert_eq!(
            ZoneError::BadTagRange {
                start: 20,
                end: 10,
                max: MAX_VLAN
            }
            .to_string(),
            "invalid tag range 20-10: use 1-4094 with start <= end"
        );
    }

    #[test]
    fn keys_and_auto_names() {
        let cases = [
            (bridge("vmbr0"), "bridge/vmbr0", "bridge-vmbr0"),
            (ZoneBacking::Vxlan {}, "vxlan", "vxlan"),
            (ZoneBacking::Overlay {}, "overlay", "overlay"),
            (physnet("ext-1"), "physnet/ext-1", "physnet-ext-1"),
            // 리소스 이름 규칙 밖의 브리지 글자는 `-`로, 끝의 `-`는 뗀다.
            (bridge("br.LAN_10"), "bridge/br.LAN_10", "bridge-br-lan-10"),
            (bridge("vmbr0."), "bridge/vmbr0.", "bridge-vmbr0"),
        ];
        for (b, key, name) in cases {
            assert_eq!(b.key(), key);
            assert_eq!(b.auto_name(), name);
            assert_eq!(crate::resource::validate_name(&b.auto_name()), Ok(()));
        }
    }

    fn net(v: serde_json::Value) -> NetworkSpec {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn expands_to_the_current_network_shape() {
        let cases = [
            (bridge("vmbr0"), None, json!({ "bridge": "vmbr0" })),
            (
                bridge("vmbr0"),
                Some(20),
                json!({ "bridge": "vmbr0", "vlan": 20 }),
            ),
            (
                ZoneBacking::Vxlan {},
                Some(1000),
                json!({ "vxlan": { "vni": 1000 } }),
            ),
            (
                ZoneBacking::Vxlan {},
                Some(MAX_VNI),
                json!({ "vxlan": { "vni": MAX_VNI } }),
            ),
            (ZoneBacking::Overlay {}, None, json!({ "sdn": {} })),
            (
                physnet("ext"),
                None,
                json!({ "sdn": { "provider": { "physnet": "ext" } } }),
            ),
            (
                physnet("ext"),
                Some(4094),
                json!({ "sdn": { "provider": { "physnet": "ext", "vlan": 4094 } } }),
            ),
        ];
        for (b, tag, want) in cases {
            let got = b.expand(tag).unwrap();
            assert_eq!(got, net(want.clone()), "{b:?} {tag:?}");
            assert_eq!(got.validate(), Ok(()));
            // 펼친 네트워크는 같은 영역에 든다.
            assert_eq!(got.zone_key(), b.key());
        }
        assert_eq!(
            ZoneBacking::Overlay {}.expand(Some(5)),
            Err(ZoneError::TagWithOverlay)
        );
        assert_eq!(
            ZoneBacking::Vxlan {}.expand(None),
            Err(ZoneError::VniRequired)
        );
        assert_eq!(
            ZoneBacking::Vxlan {}.expand(Some(0)),
            Err(ZoneError::BadTag(0, MAX_VNI))
        );
        assert_eq!(
            bridge("vmbr0").expand(Some(4095)),
            Err(ZoneError::BadTag(4095, MAX_VLAN))
        );
        assert_eq!(
            physnet("ext").expand(Some(70_000)),
            Err(ZoneError::BadTag(70_000, MAX_VLAN))
        );
    }

    #[test]
    fn networks_know_their_zone() {
        let cases = [
            (json!({ "bridge": "vmbr0", "vlan": 10 }), "bridge/vmbr0"),
            (json!({ "bridge": "vmbr1" }), "bridge/vmbr1"),
            (json!({ "vxlan": { "vni": 7 }, "mtu": 1400 }), "vxlan"),
            (json!({ "sdn": {} }), "overlay"),
            (
                json!({ "sdn": { "provider": { "physnet": "ext", "vlan": 100 } } }),
                "physnet/ext",
            ),
        ];
        for (n, key) in cases {
            assert_eq!(net(n.clone()).zone_key(), key, "{n}");
        }
        let none = NetworkSpec {
            bridge: None,
            ..net(json!({ "bridge": "x" }))
        };
        assert_eq!(none.zone_backing(), None);
        assert_eq!(none.zone_key(), "");
    }
}
