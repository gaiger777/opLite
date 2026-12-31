//! 운영 쪽 읽기(계획 196 §2.3의 1~4): 원격 등록의 주소·CA·토큰으로 VM을 찾고, 공개 백업 API의 세션(사슬 `dr`)을 열어 한 시점의
//! 바뀐 구역과 내용을 읽는다.
//!
//! 받는 답은 남의 입력이다. 세션 노드의 주소, 디스크의 수와 크기, 구역, 해시, 읽은 길이를 모두 확인한 뒤에 쓴다. 토큰은 제어
//! 평면에만 보내고, 세션 노드에는 티켓만 보낸다.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::header::{CONTENT_TYPE, HeaderMap, HeaderValue, RANGE};
use hyper::{Method, StatusCode};
use orbivisor_types::backup_api::{
    DataInfo, EXTENT_PAGE, ExtentKind, ExtentPage, FIRMWARE_TPM, FIRMWARE_UEFI_VARS,
    FIRMWARE_VM_SPEC, FinishSession, HASH_CHUNK, HashPage, OpenBackupSession, SessionOpened,
    SessionState, SessionView, TICKET_HEADER,
};
use orbivisor_types::remote::RemoteSpec;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::remote_client::{RemoteClient, RemoteConnection, RemoteError};

/// 세션이 준비되기까지(스냅샷이 VM의 Task 줄을 기다릴 수 있다)
const READY_WAIT: Duration = Duration::from_secs(300);
/// 끝낸 세션이 닫히기까지
const CLOSE_WAIT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(500);
/// 운영 쪽이 자료를 읽어 답을 시작하기까지
const DATA_WAIT: Duration = Duration::from_secs(60);
/// 구역 한 쪽(1 GiB)의 JSON
const MAX_EXTENT_JSON: usize = 16 << 20;
/// 한 번에 묻는 해시(운영 쪽이 이만큼을 읽어 셈한다)
pub(crate) const HASH_READ: u64 = 64 << 20;
const MAX_FIRMWARE: usize = 64 << 20;
/// 믿을 수 있는 VM의 디스크 수
const MAX_DISKS: usize = 64;
/// Raft에 두는 VM 설정의 상한
const MAX_SETTINGS: usize = 256 << 10;

/// 회차가 실패한 까닭
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RoundError {
    /// 기다리면 풀릴 수 있다.
    #[error("{0}")]
    Retry(String),
    /// 사람이 손대야 한다.
    #[error("{0}")]
    Stop(String),
    /// 더는 이 노드가 할 일이 아니다(노드가 바뀜, 멈춤, 에이전트를 끔).
    #[error("this node no longer runs the replication")]
    Cancelled,
}

/// 제어 평면의 실패. 인증·권한·없는 대상은 기다려도 풀리지 않는다.
fn control(e: RemoteError) -> RoundError {
    match e {
        RemoteError::Status(401 | 403 | 404, _) => RoundError::Stop(e.to_string()),
        e => RoundError::Retry(e.to_string()),
    }
}

/// 데이터 평면의 실패. 세션이 만료되거나 그 노드가 다시 켜지면 404이므로 상태로 가리지 않는다.
fn data(e: RemoteError) -> RoundError {
    RoundError::Retry(e.to_string())
}

/// 운영 쪽 답이 틀렸다.
fn wrong(what: impl std::fmt::Display) -> RoundError {
    RoundError::Stop(format!("the source answered wrongly: {what}"))
}

#[derive(Deserialize)]
struct SourceVm {
    id: Uuid,
    revision: u64,
    #[serde(default)]
    status: SourceVmStatus,
}

#[derive(Default, Deserialize)]
struct SourceVmStatus {
    #[serde(default)]
    phase: String,
}

/// 운영 쪽 VM 하나의 한 시점
pub(crate) struct SourceSession {
    pub id: Uuid,
    pub vm: Uuid,
    /// 시점을 잡기 바로 전의 VM 설정. cloud-init의 비밀번호 해시와 user-data가 가려지지 않은 채 들어 있다.
    pub settings: Value,
    /// 시점을 잡는 동안 그대로였던 VM의 revision
    pub revision: Option<u64>,
    /// 세션을 열기 전에 이미 꺼져 있었다.
    pub stopped: bool,
    /// 운영 쪽에 열린 랜섬웨어 사건이 있으면, 이 시각 뒤의 시점은 믿지 않는다(계획 203).
    pub distrust_after: Option<u64>,
    pub info: DataInfo,
    client: RemoteClient,
    origin: String,
    ticket: HeaderValue,
    /// 쉬는 연결. 동시에 읽는 수만큼 생긴다.
    idle: Mutex<Vec<RemoteConnection>>,
}

// 티켓과 VM 설정이 로그에 나가지 않게 한다.
impl std::fmt::Debug for SourceSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceSession")
            .field("id", &self.id)
            .field("vm", &self.vm)
            .finish_non_exhaustive()
    }
}

/// 무엇을 읽을지
pub(crate) struct Want<'a> {
    /// 운영 쪽 VM 이름
    pub vm: &'a str,
    /// 처음 이은 VM의 id
    pub known: Option<Uuid>,
    /// 증분의 기준
    pub since: Option<Uuid>,
    /// 이 복제의 사슬
    pub chain: &'a str,
    pub quiesce: bool,
}

impl SourceSession {
    /// 세션을 열고 준비를 기다린다. 연 뒤에 실패하면 세션을 닫는다.
    pub async fn open(remote: &RemoteSpec, want: &Want<'_>) -> Result<Self, RoundError> {
        let client =
            RemoteClient::new(&remote.url, &remote.ca_pem, &remote.token).map_err(control)?;
        let vm: SourceVm = client
            .get_json(&format!("/vms/{}", want.vm))
            .await
            .map_err(|e| match e {
                RemoteError::Status(404, _) => RoundError::Stop(format!(
                    "the source has no VM {:?}, or the API token of the remote cannot see it",
                    want.vm
                )),
                e => control(e),
            })?;
        if want.known.is_some_and(|id| id != vm.id) {
            return Err(RoundError::Stop(format!(
                "VM {:?} of the source was deleted and another VM has its name now; the recovery points of the old VM are kept. \
                 Remove the VM from the plan and add it again to replicate the new one",
                want.vm
            )));
        }
        close_left(&client, vm.id, want.chain).await?;
        let body = OpenBackupSession {
            since: want.since,
            quiesce: Some(want.quiesce),
            lease_s: None,
            chain: Some(want.chain.into()),
            firmware: true,
        };
        let opened: SessionOpened = send(
            &client,
            Method::POST,
            &format!("/vms/{}/backup-sessions", vm.id),
            &serde_json::to_value(&body).map_err(wrong)?,
        )
        .await?;
        match Self::ready(&client, remote, vm, &opened).await {
            Ok(session) => Ok(session),
            Err(e) => {
                abort(&client, opened.id).await;
                Err(e)
            }
        }
    }

    async fn ready(
        client: &RemoteClient,
        remote: &RemoteSpec,
        vm: SourceVm,
        opened: &SessionOpened,
    ) -> Result<Self, RoundError> {
        let origin = data_origin(&opened.data_url, opened.id, &remote.url).map_err(wrong)?;
        let mut ticket = HeaderValue::from_str(&opened.ticket).map_err(wrong)?;
        ticket.set_sensitive(true);
        let state = wait(client, opened.id, READY_WAIT, |s| {
            s != SessionState::Starting
        })
        .await?;
        if state != SessionState::Ready {
            return Err(RoundError::Retry(
                "the backup session of the source closed before it was ready".into(),
            ));
        }
        let now: SourceVm = client
            .get_json(&format!("/vms/{}", vm.id))
            .await
            .map_err(control)?;
        let mut session = Self {
            id: opened.id,
            vm: vm.id,
            settings: Value::Null,
            revision: (now.revision == vm.revision).then_some(vm.revision),
            stopped: vm.status.phase == "stopped",
            distrust_after: opened.distrust_after,
            info: DataInfo {
                id: opened.id,
                mode: opened.mode,
                state,
                incremental: false,
                full_reason: None,
                since: None,
                checkpoint: None,
                warning: None,
                consistency: None,
                disks: vec![],
                firmware: vec![],
                expires_in_s: 0,
            },
            client: client.clone(),
            origin,
            ticket,
            idle: Mutex::default(),
        };
        session.info = session.json("", 1 << 20).await?;
        check_disks(&session.info).map_err(wrong)?;
        session.settings = session
            .json(&format!("/firmware/{FIRMWARE_VM_SPEC}"), MAX_SETTINGS)
            .await?;
        session.info.firmware = known_firmware(&session.info.firmware);
        Ok(session)
    }

    /// 디스크 `disk`의 `offset`부터 한 쪽([`EXTENT_PAGE`])의 구역
    pub async fn extents(
        &self,
        disk: usize,
        kind: ExtentKind,
        offset: u64,
    ) -> Result<Vec<(u64, u64)>, RoundError> {
        let kind = match kind {
            ExtentKind::Changed => "changed",
            ExtentKind::Allocated => "allocated",
        };
        let path = format!("/disks/{disk}/extents?kind={kind}&offset={offset}");
        let page: ExtentPage = self.json(&path, MAX_EXTENT_JSON).await?;
        check_extents(&page, offset, self.size(disk)).map_err(wrong)
    }

    /// `offset`(1 MiB의 배수)부터 [`HASH_READ`]까지의 조각마다의 SHA-256
    pub async fn hashes(&self, disk: usize, offset: u64) -> Result<Vec<[u8; 32]>, RoundError> {
        let len = HASH_READ.min(self.size(disk) - offset);
        let path = format!("/disks/{disk}/hashes?offset={offset}&length={len}");
        let page: HashPage = self.json(&path, 1 << 20).await?;
        check_hashes(&page, offset, len).map_err(wrong)
    }

    pub async fn read(&self, disk: usize, offset: u64, len: usize) -> Result<Vec<u8>, RoundError> {
        let mut headers = HeaderMap::new();
        let range = format!("bytes={offset}-{}", offset + len as u64 - 1);
        headers.insert(RANGE, HeaderValue::from_str(&range).map_err(wrong)?);
        let path = format!("/disks/{disk}");
        let bytes = self
            .data(Method::GET, &path, headers, Bytes::new(), len)
            .await?;
        match bytes.len() == len {
            true => Ok(bytes),
            false => Err(RoundError::Retry(format!(
                "the source sent {} of {len} bytes",
                bytes.len()
            ))),
        }
    }

    /// 펌웨어 상태 `kind`. TPM 상태에는 게스트의 비밀이 있다.
    pub async fn firmware(&self, kind: &str) -> Result<Zeroizing<Vec<u8>>, RoundError> {
        let path = format!("/firmware/{kind}");
        self.data(
            Method::GET,
            &path,
            HeaderMap::new(),
            Bytes::new(),
            MAX_FIRMWARE,
        )
        .await
        .map(Zeroizing::new)
    }

    /// 세션을 성공으로 끝내 다음 증분의 기준을 남긴다. 남은 것을 확인하지 못하면 실패다(남았을 수도 있다).
    pub async fn commit(&self) -> Result<(), RoundError> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let body = serde_json::to_vec(&FinishSession { commit: true }).map_err(wrong)?;
        self.data(Method::POST, "/finish", headers, body.into(), 1 << 10)
            .await?;
        let done = |s| !matches!(s, SessionState::Ready | SessionState::Closing);
        match wait(&self.client, self.id, CLOSE_WAIT, done).await? {
            SessionState::Committed => Ok(()),
            _ => Err(RoundError::Retry(
                "the source could not keep the checkpoint of this round".into(),
            )),
        }
    }

    /// 체크포인트를 남기지 않고 닫는다. 닿지 못하면 리스가 끝날 때 닫힌다.
    pub async fn abort(&self) {
        abort(&self.client, self.id).await;
    }

    /// [`Self::abort`]하고 닫힐 때까지 기다린다(같은 사슬의 다음 세션은 그 뒤에 열린다).
    pub async fn close(&self) -> Result<(), RoundError> {
        self.abort().await;
        let done = |s| !matches!(s, SessionState::Ready | SessionState::Closing);
        wait(&self.client, self.id, CLOSE_WAIT, done)
            .await
            .map(drop)
    }

    pub fn size(&self, disk: usize) -> u64 {
        self.info.disks[disk].size
    }

    async fn json<T: DeserializeOwned>(&self, path: &str, limit: usize) -> Result<T, RoundError> {
        let body = self
            .data(Method::GET, path, HeaderMap::new(), Bytes::new(), limit)
            .await?;
        serde_json::from_slice(&body).map_err(wrong)
    }

    async fn data(
        &self,
        method: Method,
        path: &str,
        mut headers: HeaderMap,
        body: Bytes,
        limit: usize,
    ) -> Result<Vec<u8>, RoundError> {
        headers.insert(TICKET_HEADER, self.ticket.clone());
        let idle = self.idle.lock().unwrap().pop();
        let mut connection = match idle {
            Some(c) => c,
            None => self.client.connection(&self.origin).map_err(data)?,
        };
        let path = format!("/backup-data/{}{path}", self.id);
        let answer = connection
            .request(method, &path, headers, body, limit, DATA_WAIT)
            .await
            .map_err(|e| match e {
                RemoteError::Unreachable(why) => RoundError::Retry(format!(
                    "cannot reach the source node {}: {why}; every node of the source must be reachable from this cluster",
                    self.origin
                )),
                e => data(e),
            })?;
        self.idle.lock().unwrap().push(connection);
        Ok(answer)
    }
}

async fn send<T: DeserializeOwned>(
    client: &RemoteClient,
    method: Method,
    path: &str,
    body: &Value,
) -> Result<T, RoundError> {
    let answer = client
        .exchange(method, path, Some(body), None)
        .await
        .map_err(control)?;
    if !StatusCode::from_u16(answer.status).is_ok_and(|s| s.is_success()) {
        let (_, message) = answer.error();
        return Err(control(RemoteError::Status(answer.status, message)));
    }
    serde_json::from_value(answer.body).map_err(wrong)
}

/// 세션의 상태가 `done`이 될 때까지 기다린다. 실패한 세션은 까닭과 함께 오류다.
async fn wait(
    client: &RemoteClient,
    id: Uuid,
    limit: Duration,
    done: impl Fn(SessionState) -> bool,
) -> Result<SessionState, RoundError> {
    let until = tokio::time::Instant::now() + limit;
    loop {
        let view: SessionView = client
            .get_json(&format!("/backup-sessions/{id}"))
            .await
            .map_err(control)?;
        if view.state == SessionState::Failed {
            return Err(RoundError::Retry(format!(
                "the source could not open or close the backup session: {}",
                view.error.unwrap_or_default()
            )));
        }
        if done(view.state) {
            return Ok(view.state);
        }
        if tokio::time::Instant::now() >= until {
            return Err(RoundError::Retry(
                "the source is still busy with the backup session".into(),
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

/// VM의 이 사슬로 열린 채 남은 세션을 닫는다: 회차 중에 죽은 노드의 것으로, 두면 리스가 끝날 때까지 새 세션이 열리지 않는다.
async fn close_left(client: &RemoteClient, vm: Uuid, chain: &str) -> Result<(), RoundError> {
    let path = format!("/backup-sessions?target={vm}&open=true");
    let left: Vec<SessionView> = client.get_json(&path).await.map_err(control)?;
    let ours = |s: &&SessionView| s.chain.as_deref() == Some(chain);
    // 운영 쪽이 끝없이 있다고 답해도 다 기다려 주지 않는다.
    for s in left.iter().filter(ours).take(4) {
        tracing::info!(session = %s.id, "closing a backup session left open by an interrupted round");
        abort(client, s.id).await;
        let open = |s| {
            matches!(
                s,
                SessionState::Starting | SessionState::Ready | SessionState::Closing
            )
        };
        // 닫다 실패해도 끝난 것이다. 아직 열려 있으면 새 세션이 그 까닭을 알린다.
        let _ = wait(client, s.id, CLOSE_WAIT, |s| !open(s)).await;
    }
    Ok(())
}

async fn abort(client: &RemoteClient, id: Uuid) {
    let path = format!("/backup-sessions/{id}");
    if let Err(e) = client.exchange(Method::DELETE, &path, None, None).await {
        tracing::warn!(session = %id, error = %e, "cannot close a backup session of the source");
    }
}

/// 세션 노드의 원점(`https://호스트:포트`). 운영 쪽이 준 주소이므로 경로가 이 세션의 것이고, 등록한 주소와 같은 호스트가 아니면 이
/// 노드나 이 링크를 가리키지 않을 때만 받는다(붙은 뒤에는 등록한 CA의 인증서인지 TLS가 확인하고, 그 전에는 아무것도 보내지 않는다).
fn data_origin(url: &str, session: Uuid, remote: &str) -> Result<String, String> {
    let bad = || "the address of the session is not one of its nodes".to_string();
    let rest = url.strip_prefix("https://").ok_or_else(bad)?;
    let (authority, path) = rest.split_once('/').ok_or_else(bad)?;
    if path != format!("api/v1/backup-data/{session}") || authority.contains(['@', '?', '#', '\\'])
    {
        return Err(bad());
    }
    let origin = orbivisor_types::remote::normalize_url(&format!("https://{authority}"))
        .map_err(|_| bad())?;
    let host = host_of(&origin);
    let here = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || ip.to_ipv4_mapped().is_some()
        }
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    };
    match here && host != host_of(remote) {
        true => Err(bad()),
        false => Ok(origin),
    }
}

/// `https://호스트[:포트]`의 호스트(IPv6 주소는 괄호 없이)
fn host_of(url: &str) -> &str {
    let authority = url.strip_prefix("https://").unwrap_or(url);
    match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => authority.split([':', '/']).next().unwrap_or(authority),
    }
}

/// 받을 펌웨어 상태. 하나가 [`MAX_FIRMWARE`]까지 메모리에 놓이므로, 운영 쪽이 준 이름 가운데 아는 것만 한 번씩 받는다.
fn known_firmware(offered: &[String]) -> Vec<String> {
    let known = [FIRMWARE_UEFI_VARS, FIRMWARE_TPM].map(String::from);
    known.into_iter().filter(|k| offered.contains(k)).collect()
}

fn check_disks(info: &DataInfo) -> Result<(), String> {
    if info.disks.len() > MAX_DISKS {
        return Err(format!("the VM has {} disks", info.disks.len()));
    }
    let mut ids = BTreeSet::new();
    for (i, d) in info.disks.iter().enumerate() {
        if d.index != i || d.size == 0 || d.size % 512 != 0 || !ids.insert(d.volume_id) {
            return Err(format!("disk {i} is not valid"));
        }
    }
    Ok(())
}

/// 구역이 이 쪽 안에서 차례대로 겹치지 않는다. 덜 본 채로 끝났다고 하면 바뀐 구역을 빠뜨리므로, 다음 쪽이 바로 이 쪽의 끝인지도 본다.
fn check_extents(page: &ExtentPage, offset: u64, size: u64) -> Result<Vec<(u64, u64)>, String> {
    let end = offset.saturating_add(EXTENT_PAGE).min(size);
    let mut at = offset;
    let mut out = Vec::with_capacity(page.extents.len());
    for e in &page.extents {
        let to = e.offset.checked_add(e.length);
        if e.length == 0 || e.offset < at || to.is_none_or(|to| to > end) {
            return Err(format!(
                "extent {}+{} is outside {at}..{end}",
                e.offset, e.length
            ));
        }
        out.push((e.offset, e.length));
        at = e.offset + e.length;
    }
    match page.next == (end < size).then_some(end) {
        true => Ok(out),
        false => Err(format!("the page after {end} of {size} is {:?}", page.next)),
    }
}

fn check_hashes(page: &HashPage, offset: u64, len: u64) -> Result<Vec<[u8; 32]>, String> {
    let want = len.div_ceil(u64::from(HASH_CHUNK));
    if page.offset != offset || page.chunk != HASH_CHUNK || page.sha256.len() as u64 != want {
        return Err("the list of hashes is not what was asked".into());
    }
    page.sha256
        .iter()
        .map(|h| {
            let mut out = [0; 32];
            hex::decode_to_slice(h, &mut out).map_err(|_| "a hash is not valid".to_string())?;
            Ok(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use orbivisor_types::backup_api::DataExtent;

    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn only_known_firmware_states_are_read_once_each() {
        let mut offered = vec!["tpm".to_string(); 1000];
        offered.extend(["../info".into(), "vm-spec".into(), "uefi-vars".into()]);
        assert_eq!(known_firmware(&offered), ["uefi-vars", "tpm"]);
        assert!(known_firmware(&["vm-spec".into()]).is_empty());
    }

    #[test]
    fn a_data_url_must_point_at_a_node_of_the_source() {
        let id = Uuid::from_u128(7);
        let origin = |host: &str, remote: &str| {
            data_origin(
                &format!("https://{host}/api/v1/backup-data/{id}"),
                id,
                remote,
            )
        };
        let remote = "https://10.0.0.1:8006";
        for host in [
            "10.0.0.2:8006",
            "10.0.0.1:8006",
            "node2.example:8006",
            "[fd00::2]:8006",
        ] {
            assert_eq!(origin(host, remote), Ok(format!("https://{host}")));
        }
        for host in [
            "127.0.0.1:8006",
            "localhost:8006",
            "169.254.169.254",
            "0.0.0.0:8006",
            "[::1]:8006",
            "[fe80::1]:8006",
            "[::ffff:127.0.0.1]:8006",
            "10.0.0.1:8006@10.0.0.9",
            "user:pw@10.0.0.2:8006",
            "",
        ] {
            assert!(origin(host, remote).is_err(), "{host}");
        }
        // 등록한 주소가 이 노드면(한 노드에서 하는 시험) 받는다.
        assert!(origin("127.0.0.1:9000", "https://127.0.0.1:8006").is_ok());
        for url in [
            format!("http://10.0.0.2:8006/api/v1/backup-data/{id}"),
            format!("https://10.0.0.2:8006/api/v1/backup-data/{}", Uuid::nil()),
            format!("https://10.0.0.2:8006/api/v1/backup-data/{id}/../../vms"),
            format!("https://10.0.0.2:8006/api/v1/backup-data/{id}?x=1"),
            format!("https://10.0.0.2:8006/x/api/v1/backup-data/{id}"),
        ] {
            assert!(data_origin(&url, id, remote).is_err(), "{url}");
        }
    }

    #[test]
    fn extents_outside_the_disk_are_refused() {
        let page = |extents: &[(u64, u64)], next| ExtentPage {
            extents: extents
                .iter()
                .map(|&(offset, length)| DataExtent { offset, length })
                .collect(),
            next,
        };
        let check = |p: ExtentPage, offset, size| check_extents(&p, offset, size);
        assert_eq!(
            check(page(&[(0, 512), (1024, 512)], None), 0, 2048),
            Ok(vec![(0, 512), (1024, 512)])
        );
        assert_eq!(check(page(&[], Some(GIB)), 0, 3 * GIB), Ok(vec![]));
        assert_eq!(check(page(&[], None), 2 * GIB, 3 * GIB), Ok(vec![]));
        for (p, offset, size) in [
            // 디스크 밖, 이 쪽의 앞, 겹침, 빈 구역, 넘침
            (page(&[(1024, 2048)], None), 0, 2048),
            (page(&[(0, 512)], None), GIB, GIB + 4096),
            (page(&[(0, 1024), (512, 512)], None), 0, 2048),
            (page(&[(0, 0)], None), 0, 2048),
            (page(&[(u64::MAX, 2)], None), 0, 2048),
            // 앞으로 가지 않는 다음 쪽, 건너뛴 다음 쪽, 끝까지 보지 않고 끝남
            (page(&[], Some(0)), 0, 3 * GIB),
            (page(&[], Some(2 * GIB)), 0, 3 * GIB),
            (page(&[], None), 0, 3 * GIB),
        ] {
            assert!(check(p.clone(), offset, size).is_err(), "{p:?}");
        }
    }

    #[test]
    fn hashes_must_cover_what_was_asked() {
        let page = |n: usize| HashPage {
            offset: 0,
            chunk: HASH_CHUNK,
            sha256: vec!["ab".repeat(32); n],
            next: None,
        };
        let len = 2 * u64::from(HASH_CHUNK) + 1;
        assert_eq!(check_hashes(&page(3), 0, len).unwrap()[2], [0xab; 32]);
        assert!(check_hashes(&page(2), 0, len).is_err());
        assert!(check_hashes(&page(3), u64::from(HASH_CHUNK), len).is_err());
        let mut bad = page(3);
        bad.sha256[1] = "zz".repeat(32);
        assert!(check_hashes(&bad, 0, len).is_err());
    }
}
