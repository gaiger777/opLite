// 홈 "지난 24시간"(계획 115, 설계 §1): 밤사이 일어난 일을 한 줄씩. 화면 없는 판단(무엇을 넣고, 무엇이 풀렸나)만 둔다.
import type { AlertView, NotificationRecord } from "@/alerts/alerts";
import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";

export const RECENT_WINDOW_MS = 24 * 60 * 60 * 1000;

/** 실패가 아니어도 넣는 작업: HA 복구, 본딩 포트 이상, 노드 리스 끊김(계획 117 — 펜싱 문턱 절반 넘는 끊김) */
const INCIDENT_OPS = new Set(["vm-ha-recover", "bond-degraded", "node-lease-lost"]);

/** 같은 대상의 같은 알림이 여러 알림 대상으로 나간 것을 한 번으로 보는 틈 */
const SAME_SEND_MS = 60_000;

export interface RecentRow {
  id: string;
  at: number;
  kind: "task" | "alert";
  tone: "danger" | "warning" | "info";
  /** 작업이면 작업 id(서랍), 경보면 규칙 이름 · 대상 */
  task?: string;
  title?: string;
  /** 저절로 풀렸다(경보 풀림, 뒤에 같은 작업이 성공) — "→ 복구"를 붙이고 흐리게 */
  recovered: boolean;
}

/**
 * `since`(기본: 지난 `RECENT_WINDOW_MS`)부터의 사건, 새 것부터:
 * - 작업: 실패(같은 종류·같은 대상의 작업이 뒤에 성공했으면 복구됨), HA 복구·본딩 포트 이상·노드 리스 끊김(끝난 것). 대상이 지워진 실패도 넣는다
 *   ("지금 처리할 것"에서 뺀 것은 여기에만 있다).
 * - 경보: 보낸 알림 기록의 울림(같은 규칙·대상의 풀림이 뒤에 있으면 복구됨)·풀림(울림이 창 밖이면 풀림 한 줄)·사건, 그리고 창
 *   안에 울리기 시작해 아직 울리는 경보(알림 대상이 없어 기록이 없을 때도 보이게).
 */
export function recentRows({
  tasks,
  records,
  active,
  now,
  since = now - RECENT_WINDOW_MS,
  ruleTitle = (name) => name,
}: {
  tasks: readonly Task[];
  records: readonly NotificationRecord[];
  active: readonly AlertView[];
  now: number;
  /** 창의 시작(밀리초). 없으면 지난 24시간 — "마지막 접속 이후"는 그 앞 로그인 때다. */
  since?: number;
  /** 경보 줄의 규칙 이름(규칙 이름, 지금 울리면 조건 종류) — 화면은 `alertRuleTitle` */
  ruleTitle?: (name: string, condition?: string) => string;
}): RecentRow[] {
  const rows: RecentRow[] = [];

  const inWindow = tasks.filter((task) => uuidTime(task.id).getTime() >= since);
  const sameJob = (a: Task, b: Task) =>
    a.spec.op.kind === b.spec.op.kind && a.spec.target === b.spec.target;
  for (const task of inWindow) {
    const state = task.status.state;
    const at = uuidTime(task.id).getTime();
    if (state === "failed") {
      const recovered = inWindow.some(
        (later) => later.id > task.id && later.status.state === "succeeded" && sameJob(later, task),
      );
      rows.push({
        id: `task:${task.id}`,
        at,
        kind: "task",
        tone: "warning",
        task: task.id,
        recovered,
      });
    } else if (state === "succeeded" && INCIDENT_OPS.has(task.spec.op.kind)) {
      rows.push({
        id: `task:${task.id}`,
        at,
        kind: "task",
        tone: task.spec.op.kind === "vm-ha-recover" ? "info" : "warning",
        task: task.id,
        recovered: false,
      });
    }
  }

  // 경보: 오래된 것부터 읽어 울림 → 풀림을 잇는다
  const severity = new Map<string, AlertView["severity"]>(
    active.map((a) => [`${a.rule_name}|${a.subject.name}`, a.severity]),
  );
  const toneOf = (key: string) => (severity.get(key) === "critical" ? "danger" : "warning");
  const open = new Map<string, RecentRow>();
  // 사건·풀림의 마지막 시각(여러 알림 대상으로 나간 같은 기록을 한 번으로)
  const lastSeen = new Map<string, number>();
  const repeated = (key: string, at: number) => {
    const last = lastSeen.get(key);
    lastSeen.set(key, at);
    return last !== undefined && at - last < SAME_SEND_MS;
  };
  const sorted = records
    .filter((r) => r.state !== "test" && r.at >= since)
    .sort((a, b) => a.at - b.at);
  for (const r of sorted) {
    const key = `${r.rule ?? ""}|${r.subject ?? ""}`;
    const title = [r.rule && ruleTitle(r.rule), r.subject].filter(Boolean).join(" · ");
    if (r.state === "firing") {
      if (open.has(key)) continue;
      const row: RecentRow = {
        id: `alert:${key}:${r.at}`,
        at: r.at,
        kind: "alert",
        tone: toneOf(key),
        title,
        recovered: false,
      };
      open.set(key, row);
      rows.push(row);
    } else if (r.state === "resolved") {
      const row = open.get(key);
      if (repeated(`resolved|${key}`, r.at) && !row) continue;
      if (row) {
        row.recovered = true;
        row.tone = "warning";
        open.delete(key);
      } else {
        rows.push({
          id: `alert:${key}:${r.at}`,
          at: r.at,
          kind: "alert",
          tone: "warning",
          title,
          recovered: true,
        });
      }
    } else {
      if (repeated(`event|${key}`, r.at)) continue;
      rows.push({
        id: `alert:${key}:${r.at}`,
        at: r.at,
        kind: "alert",
        tone: "info",
        title,
        recovered: false,
      });
    }
  }
  for (const a of active) {
    const key = `${a.rule_name}|${a.subject.name}`;
    if (a.since < since || open.has(key)) continue;
    rows.push({
      id: `alert:${key}:${a.since}`,
      at: a.since,
      kind: "alert",
      tone: a.severity === "critical" ? "danger" : "warning",
      title: `${ruleTitle(a.rule_name, a.condition)} · ${a.subject.name}`,
      recovered: false,
    });
  }
  return rows.sort((a, b) => b.at - a.at);
}
