// 배치 규칙 미리보기(계획 120 §2): 작성기 rail의 "미리보기" 칸. 서버 `POST /placement-rules/-preview`가 저장 검사·위반 판정·
// 균형 조정기 한 회차를 저장하지 않은 규칙으로 돌린 결과를 문장으로 보인다(화면은 판단하지 않는다).
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";

export type RulePreview = components["schemas"]["PlacementRulePreview"];
type Violation = components["schemas"]["RuleViolation"];

/** 처음 보일 VM 수(나머지는 "n대 더") */
const SHOWN = 6;

function line(t: TFunction, v: Violation, mode: RulePreview["mode"]): string {
  const at = `${v.vm_name} · ${v.node}`;
  if (!v.hard) {
    return t("placementCreate.preview.soft", { at });
  }
  if (!v.running) {
    return t("placementCreate.preview.stopped", { at });
  }
  if (v.move_to) {
    return t(`placementCreate.preview.move.${mode}`, { at, to: v.move_to });
  }
  return t("placementCreate.preview.stays", {
    at,
    why: t(`placementCreate.preview.why.${v.stays ?? "no_target"}`, {
      defaultValue: v.stays ?? "",
    }),
  });
}

export function PlacementPreview({ t, preview }: { t: TFunction; preview: RulePreview }) {
  const list = preview.violations;
  const moving = list.filter((v) => v.move_to).length;
  return (
    <div className="flex flex-col gap-1.5" data-placement-preview>
      <p className="text-sm">
        {list.length === 0
          ? t("placementCreate.preview.clean", { count: preview.matched })
          : t("placementCreate.preview.breaking", {
              count: list.length,
              total: preview.matched,
              moving,
            })}
      </p>
      {list.length > 0 && (
        <ul className="flex flex-col gap-0.5 text-xs">
          {list.slice(0, SHOWN).map((v) => (
            <li key={v.vm} className="break-words" data-hard={v.hard ? "" : undefined}>
              {line(t, v, preview.mode)}
            </li>
          ))}
          {list.length > SHOWN && (
            <li className="text-muted-foreground">
              {t("placementCreate.preview.more", { count: list.length - SHOWN })}
            </li>
          )}
        </ul>
      )}
      {list.some((v) => v.hard && v.running) && (
        <p className="text-xs text-muted-foreground">
          {t(`placementCreate.preview.mode.${preview.mode}`)}
        </p>
      )}
      {!preview.loads_known && list.some((v) => v.hard && v.running) && (
        <p className="text-xs text-muted-foreground">{t("placementCreate.preview.noLoads")}</p>
      )}
      {preview.hidden_vms > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("placementCreate.preview.hidden", { count: preview.hidden_vms })}
        </p>
      )}
    </div>
  );
}
