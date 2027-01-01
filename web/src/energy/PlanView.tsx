// DPM 판단 보기(계획 93-7, 설계 §9·§10): 끌 노드와 그 계획(옮길 VM 수·끈 뒤 N+1·아낄 W·까닭), 깨울 노드와 까닭, 끄기를 멈춘
// 클러스터 까닭, 노드마다 후보가 아닌 첫 까닭 표. 설정 › 에너지의 미리 보기와 용량 계획 › 전원 탭이 함께 쓴다.
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { useRows } from "@/components/Pager";
import { StatusChip } from "@/components/StatusChip";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatWatts, type OffHold } from "@/energy/model";

type S = components["schemas"];

/** 리더 판단의 모양(미리 보기 `DpmPlan`과 게시판 `DpmBoard`가 같은 칸을 쓴다) */
export interface PlanLike {
  hold?: OffHold;
  off?: S["OffPlan"];
  wake?: S["WakePlan"][];
  skipped?: S["Skip"][];
}

/** 끄기 계획 한 줄("node4를 끔: VM 6개 옮김 · 끈 뒤 N+1 ok · 아낌 약 180 W") */
export function OffLine({ off, name }: { off: S["OffPlan"]; name: string }) {
  const { t, i18n } = useTranslation();
  return (
    <div className="flex flex-col gap-1">
      <p className="font-medium">
        {t("energy.plan.off", {
          node: name,
          moves: off.moves,
          readiness: t(`energy.readiness.${off.readiness_after}`),
        })}
        {off.saved_w !== undefined &&
          ` · ${t("energy.plan.saves", { w: formatWatts(off.saved_w, i18n.language) })}`}
      </p>
      {off.reasons.length > 0 && (
        <ul className="list-disc pl-5 text-xs text-muted-foreground">
          {off.reasons.map((r) => (
            <li key={r}>{r}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function PlanView({
  plan,
  names,
}: {
  plan: PlanLike;
  /** 노드 id → 이름 */
  names: ReadonlyMap<string, string>;
}) {
  const { t } = useTranslation();
  const name = (id: string) => names.get(id) ?? id;
  const skipped = plan.skipped ?? [];
  const { rows, pager } = useRows("dpm-skipped", skipped);
  const wake = plan.wake ?? [];
  return (
    <div className="flex min-w-0 flex-col gap-3 text-sm">
      {plan.off ? (
        <div
          data-plan-off
          className="rounded-md border border-success/40 bg-success-soft px-3 py-2"
        >
          <OffLine off={plan.off} name={name(plan.off.node)} />
        </div>
      ) : (
        <p data-plan-none className="rounded-md border px-3 py-2">
          {plan.hold ? t(`energy.hold.${plan.hold}`) : t("energy.plan.noOff")}
        </p>
      )}
      {wake.length > 0 && (
        <ul className="flex flex-col gap-1" aria-label={t("energy.plan.wakeList")}>
          {wake.map((w) => (
            <li key={w.node} className="flex flex-wrap items-center gap-2">
              <StatusChip tone="info">{t("energy.plan.wake", { node: name(w.node) })}</StatusChip>
              <span className="text-muted-foreground">
                {t(`energy.wakeReason.${w.reason}`)} · {t(`energy.wake.${w.method}`)}
                {!w.auto && ` · ${t("energy.plan.recommendOnly")}`}
              </span>
            </li>
          ))}
        </ul>
      )}
      {skipped.length > 0 && (
        <div className="min-w-0 overflow-x-auto">
          <Table aria-label={t("energy.plan.skipped")}>
            <TableHeader>
              <TableRow>
                <TableHead>{t("common.name")}</TableHead>
                <TableHead>{t("energy.plan.why")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((s) => (
                <TableRow key={s.node} data-skip={s.code}>
                  <TableCell className="font-medium whitespace-nowrap">{name(s.node)}</TableCell>
                  <TableCell className="whitespace-normal">
                    <span>{t(`energy.refusal.${s.code}`)}</span>
                    {s.detail && (
                      <span className="block text-xs text-muted-foreground">{s.detail}</span>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
      {pager}
    </div>
  );
}
