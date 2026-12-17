//! 백업 일정·보관 미리보기(계획 120 §1): 저장하지 않은 일정·보존 규칙으로 앞으로 `days`일 동안 어떤 백업이 언제 만들어지고 언제
//! 지워지나. 판단은 리더가 실행 끝마다 부르는 [`retention_of`]와 일정의 [`next_run`]을 그대로 부르고, 증분 체인은 노드 Task와
//! 같은 셈(앞 백업이 부모, 체인 증분이 `full_every`면 전체)이다. VM 하나의 모의 백업으로 돌린다(VM마다 같은 차례라서).

use std::sync::Arc;

use axum::extract::State;
use orbivisor_types::backup::{BackupPhase, BackupSpec};
use orbivisor_types::backup_job::{
    BackupJobSpec, CopyTarget, JobSchedule, Keep, VmSelector, next_run,
};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::backup_jobs::{Kept, retention_of};
use crate::backups::now;
use crate::error::{ApiError, Json};
use crate::state::AppState;

pub(crate) const DEFAULT_DAYS: u32 = 90;
pub(crate) const MIN_DAYS: u32 = 7;
pub(crate) const MAX_DAYS: u32 = 366;
const DAY: u64 = 86_400;

/// 미리 볼 작업 값(만들기 폼의 지금 값 — 풀·이름은 없어도 된다)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupJobPreviewRequest {
    pub schedule: JobSchedule,
    #[serde(default)]
    pub keep: Keep,
    #[serde(default)]
    pub full_every: u32,
    #[serde(default)]
    #[schema(nullable = false)]
    pub copy_to: Option<CopyTarget>,
    /// 고를 VM(크기 추정과 VM 수). 없으면 VM 하나로 센다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub vms: Option<VmSelector>,
    /// 볼 날 수(7~366, 기본 90)
    #[serde(default)]
    #[schema(nullable = false)]
    pub days: Option<u32>,
}

/// 모의 실행 하나(VM 하나의 백업)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PreviewRun {
    /// 만든 때(유닉스 초)
    pub at: u64,
    /// 전체 백업(아니면 증분)
    pub full: bool,
    /// 보존 정리가 지운 때(그 뒤 실행이 끝난 때). 없으면 끝까지 남는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub deleted_at: Option<u64>,
}

/// 크기 추정: 고른 VM의 최근 `ready` 백업 크기(전체·증분 따로 평균)로 끝에 남는 백업을 센 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PreviewEstimate {
    /// 끝에 남는 백업의 저장 공간(모든 고른 VM — 크기를 아는 VM만)
    pub bytes: u64,
    /// 크기를 안 VM 수(백업이 있는 VM)
    pub sized_vms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BackupJobPreview {
    /// 시작(지금, 유닉스 초)과 끝
    pub from: u64,
    pub to: u64,
    /// VM 하나의 실행(시간 순)
    pub runs: Vec<PreviewRun>,
    /// 복사본(`copy_to`)의 실행 — 같은 시각, 복사 대상 저장소의 보존 규칙으로
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub copies: Vec<PreviewRun>,
    /// 끝에 남는 백업 수(VM 하나)
    pub kept: u32,
    /// 고른 VM 수(지금 클러스터 — `vms`가 없으면 없음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub vms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub estimate: Option<PreviewEstimate>,
}

/// 모의 시각표: `from` 뒤 `days`일 동안의 실행마다 VM 하나의 백업을 만들고 그 실행 끝에 보존 정리를 한다. 백업 id는 만든 차례대로
/// 커지는 수(보존 판단이 id 차례를 만든 차례로 본다 — v7과 같은 뜻)다.
pub(crate) fn simulate(
    schedule: &JobSchedule,
    keep: &Keep,
    full_every: u32,
    copy: Option<&CopyTarget>,
    from: u64,
    days: u32,
) -> (Vec<PreviewRun>, Vec<PreviewRun>) {
    let job = Uuid::from_u128(1);
    let vm = Uuid::from_u128(2);
    let to = from + u64::from(days) * DAY;
    let store = || None::<String>;
    let copy_store = copy.map(|c| c.store.clone());
    let mut items: Vec<Kept> = Vec::new();
    let mut runs: Vec<(Uuid, PreviewRun)> = Vec::new();
    let mut copies: Vec<(Uuid, PreviewRun)> = Vec::new();
    let mut next_id = 16u128;
    let mut at = next_run(schedule, from);
    while at <= to {
        // 증분: 남아 있는 가장 새 백업이 부모, 그 체인의 증분이 한도면 전체(노드 Task의 `max_chain`과 같은 셈)
        let primary: Vec<&Kept> = items.iter().filter(|b| b.store == store()).collect();
        let parent = (full_every > 0)
            .then(|| primary.iter().max_by_key(|b| b.id).map(|b| b.id))
            .flatten()
            .filter(|p| increments(*p, &items) < full_every);
        let id = Uuid::from_u128(next_id);
        next_id += 1;
        let kept = |id, store, parent| Kept {
            id,
            job: Some(job),
            vm,
            pool: String::new(),
            store,
            phase: BackupPhase::Ready,
            created_at: Some(at),
            parent,
        };
        items.push(kept(id, store(), parent));
        runs.push((
            id,
            PreviewRun {
                at,
                full: parent.is_none(),
                deleted_at: None,
            },
        ));
        // 복사본은 전체 백업 하나(복사가 체인을 펼친다 — 계획 68)
        if copy_store.is_some() {
            let cid = Uuid::from_u128(next_id);
            next_id += 1;
            items.push(kept(cid, copy_store.clone(), None));
            copies.push((
                cid,
                PreviewRun {
                    at,
                    full: true,
                    deleted_at: None,
                },
            ));
        }
        let gone = retention_of(job, keep, copy, &items);
        items.retain(|b| !gone.contains(&b.id));
        for (id, run) in runs.iter_mut().chain(copies.iter_mut()) {
            if run.deleted_at.is_none() && gone.contains(id) {
                run.deleted_at = Some(at);
            }
        }
        at = next_run(schedule, at);
    }
    let strip = |v: Vec<(Uuid, PreviewRun)>| v.into_iter().map(|(_, r)| r).collect();
    (strip(runs), strip(copies))
}

/// 백업 `id`에서 부모를 거슬러 전체 백업까지 센 증분 수(`id`가 증분이면 그것도 센다)
fn increments(id: Uuid, items: &[Kept]) -> u32 {
    let mut n = 0;
    let mut at = items.iter().find(|b| b.id == id).and_then(|b| b.parent);
    while let Some(p) = at {
        n += 1;
        at = items.iter().find(|b| b.id == p).and_then(|b| b.parent);
    }
    n
}

/// 저장하지 않은 일정·보존 규칙으로 앞으로 `days`일(기본 90)의 백업을 모의로 만들고 지운다(아무것도 바꾸지 않음). 판단은 리더의
/// 보존 정리와 같은 함수다. `vms`가 있으면 지금 고르는 VM 수와, 그 VM들의 최근 백업 크기로 끝에 남는 저장 공간을 어림한다.
/// 권한은 백업 작업 쓰기와 같다.
#[utoipa::path(post, path = "/backup-jobs/-preview", tag = "backups",
    request_body = BackupJobPreviewRequest,
    responses((status = 200, body = BackupJobPreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_backup_job(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<BackupJobPreviewRequest>,
) -> Result<Json<BackupJobPreview>, ApiError> {
    state.authorize(&principal, Action::Write, BackupJobSpec::KIND)?;
    req.schedule
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let days = req.days.unwrap_or(DEFAULT_DAYS);
    if !(MIN_DAYS..=MAX_DAYS).contains(&days) {
        return Err(ApiError::bad_request(format!(
            "days must be between {MIN_DAYS} and {MAX_DAYS}"
        )));
    }
    let from = now();
    let (runs, copies) = simulate(
        &req.schedule,
        &req.keep,
        req.full_every,
        req.copy_to.as_ref(),
        from,
        days,
    );
    let kept = runs.iter().filter(|r| r.deleted_at.is_none()).count() as u32;
    let mut out = BackupJobPreview {
        from,
        to: from + u64::from(days) * DAY,
        kept,
        vms: None,
        estimate: None,
        runs,
        copies,
    };
    if let Some(selector) = &req.vms {
        let vms = state.cluster.list::<VmSpec>()?.1;
        let picked: Vec<Uuid> = vms
            .iter()
            .filter(|vm| selector.matches(vm))
            .map(|vm| vm.id)
            .collect();
        out.vms = Some(picked.len() as u32);
        let backups = state.cluster.list::<BackupSpec>()?.1;
        let kept_full = out
            .runs
            .iter()
            .filter(|r| r.deleted_at.is_none() && r.full)
            .count() as u64;
        let kept_inc = u64::from(kept) - kept_full;
        let mut bytes = 0u64;
        let mut sized = 0u32;
        for vm in picked {
            let size = |full: bool| {
                let sizes: Vec<u64> = backups
                    .iter()
                    .filter(|b| b.spec.vm == vm && b.status.phase == BackupPhase::Ready)
                    .filter(|b| b.status.parent.is_none() == full)
                    .map(|b| b.status.disks.iter().map(|d| d.stored_bytes).sum())
                    .collect();
                (!sizes.is_empty()).then(|| sizes.iter().sum::<u64>() / sizes.len() as u64)
            };
            let Some(full) = size(true) else { continue };
            // 증분 크기를 모르면 전체 크기로(넉넉히)
            let inc = size(false).unwrap_or(full);
            bytes = bytes.saturating_add(full * kept_full + inc * kept_inc);
            sized += 1;
        }
        out.estimate = (sized > 0).then_some(PreviewEstimate {
            bytes,
            sized_vms: sized,
        });
    }
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::backup_job::Weekday;

    use super::*;

    /// 2026-12-17 00:00 UTC(목요일)
    const FROM: u64 = 1_797_465_600;

    fn daily() -> JobSchedule {
        JobSchedule {
            at: "03:00".into(),
            days: vec![],
        }
    }

    fn kept(runs: &[PreviewRun]) -> usize {
        runs.iter().filter(|r| r.deleted_at.is_none()).count()
    }

    #[test]
    fn keep_last_keeps_the_newest_and_deletes_each_older_one_after_the_next_run() {
        let keep = Keep {
            last: 3,
            ..Default::default()
        };
        let (runs, copies) = simulate(&daily(), &keep, 0, None, FROM, 10);
        assert_eq!(runs.len(), 10);
        assert!(copies.is_empty());
        assert_eq!(kept(&runs), 3);
        // 첫 백업은 넷째 실행이 끝날 때 지운다.
        assert_eq!(runs[0].deleted_at, Some(runs[3].at));
        assert!(runs.iter().all(|r| r.full));
        assert!(runs[7..].iter().all(|r| r.deleted_at.is_none()));
    }

    #[test]
    fn daily_weekly_monthly_over_ninety_days() {
        let keep = Keep {
            last: 0,
            daily: 7,
            weekly: 4,
            monthly: 3,
        };
        let (runs, _) = simulate(&daily(), &keep, 0, None, FROM, 90);
        assert_eq!(runs.len(), 90);
        // 날 7 + 그 앞 주 4 + 그 앞 달 — 서버의 prune과 같은 셈
        let n = kept(&runs);
        assert!((12..=14).contains(&n), "{n}");
        // 가장 새 일곱은 남는다.
        assert!(runs[83..].iter().all(|r| r.deleted_at.is_none()));
    }

    #[test]
    fn weekly_days_only_run_on_those_days() {
        let schedule = JobSchedule {
            at: "01:30".into(),
            days: vec![Weekday::Mon, Weekday::Fri],
        };
        let (runs, _) = simulate(&schedule, &Keep::default(), 0, None, FROM, 28);
        assert_eq!(runs.len(), 8);
        // 규칙이 모두 0이면 지우지 않는다.
        assert_eq!(kept(&runs), 8);
    }

    #[test]
    fn incremental_chains_restart_with_a_full_and_keep_parents_of_what_stays() {
        let keep = Keep {
            last: 2,
            ..Default::default()
        };
        let (runs, _) = simulate(&daily(), &keep, 3, None, FROM, 12);
        let fulls: Vec<usize> = (0..runs.len()).filter(|&i| runs[i].full).collect();
        assert_eq!(fulls, vec![0, 4, 8]);
        // 남는 둘(10·11)의 조상(8·9)도 남는다.
        let left: Vec<usize> = (0..runs.len())
            .filter(|&i| runs[i].deleted_at.is_none())
            .collect();
        assert_eq!(left, vec![8, 9, 10, 11]);
    }

    #[test]
    fn copies_follow_their_own_keep() {
        let keep = Keep {
            last: 2,
            ..Default::default()
        };
        let copy = CopyTarget {
            store: "offsite".into(),
            keep: Some(Keep {
                last: 5,
                ..Default::default()
            }),
        };
        let (runs, copies) = simulate(&daily(), &keep, 0, Some(&copy), FROM, 10);
        assert_eq!(kept(&runs), 2);
        assert_eq!(kept(&copies), 5);
    }
}
