// 노드 하드웨어의 작은 표시(계획 82-6): 대시보드 노드 카드 머리의 칩(주의 이상일 때만)과 지도 카드·서랍의 작은 표(전체 단계 +
// 이상 부품 몇 개). 첫 화면 묶음 문구(`hardware.*`)만 쓴다.
import { Cpu } from "lucide-react";
import { useTranslation } from "react-i18next";

import { StatusChip } from "@/components/StatusChip";
import { badComponents, type HwStatus, isHardwareBad, TONE } from "@/hardware/model";
import { stateHint } from "@/stateHints/stateHint";

/** 이상 부품 이름 몇 개("PSU2, Fan3 외 2개") */
function partsText(
  t: (key: string, o?: Record<string, unknown>) => string,
  hw: HwStatus,
  max: number,
) {
  const bad = badComponents(hw);
  const head = bad.slice(0, max).map((c) => c.id);
  const rest = bad.length - head.length;
  return rest > 0
    ? `${head.join(", ")} ${t("hardware.map.more", { count: rest })}`
    : head.join(", ");
}

/** 하드웨어가 주의·위험이면 칩("하드웨어 위험"), 아니면 아무것도 */
export function HardwareChip({ hw }: { hw: HwStatus | undefined }) {
  const { t } = useTranslation();
  if (!hw || !isHardwareBad(hw)) return null;
  const parts = partsText(t, hw, 3);
  const text = t("hardware.chip", { health: t(`hardware.health.${hw.overall}`) });
  return (
    <StatusChip
      tone={TONE[hw.overall]}
      icon={Cpu}
      hint={stateHint(hw.overall === "critical" ? "hardware.critical" : "hardware.warning", {
        parts,
      })}
    >
      {text}
    </StatusChip>
  );
}

/** 지도 카드·서랍의 작은 하드웨어 표: 전체 단계와 이상 부품(3개까지 이름) */
export function HardwareMini({ hw }: { hw: HwStatus | undefined }) {
  const { t } = useTranslation();
  if (!hw) return null;
  const bad = badComponents(hw);
  return (
    <div data-hardware-mini className="flex min-w-0 flex-col gap-1">
      <p className="flex items-center gap-2">
        <span className="text-muted-foreground">{t("hardware.map.title")}</span>
        <StatusChip tone={TONE[hw.overall]}>{t(`hardware.health.${hw.overall}`)}</StatusChip>
      </p>
      {bad.length === 0 ? (
        <p className="text-muted-foreground">{t("hardware.map.allOk")}</p>
      ) : (
        <ul className="flex min-w-0 flex-col gap-0.5">
          {bad.slice(0, 3).map((c) => (
            <li key={`${c.kind}/${c.id}`} className="flex min-w-0 gap-2">
              <span className="shrink-0 font-medium">{c.id}</span>
              <span className="truncate text-muted-foreground">
                {t(`hardware.health.${c.health}`)}
                {c.reason ? ` · ${c.reason}` : ""}
              </span>
            </li>
          ))}
          {bad.length > 3 && (
            <li className="text-muted-foreground">
              {t("hardware.map.more", { count: bad.length - 3 })}
            </li>
          )}
        </ul>
      )}
    </div>
  );
}
