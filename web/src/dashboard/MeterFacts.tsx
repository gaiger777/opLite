// 숫자 사실과 사용 막대를 함께 그리는 묶음(대시보드 2차 리뷰 1): 자세히 판·클러스터 정보·노드 자세히가 쓴다. 고정 값(할당·실행
// 중·전체 용량)은 숫자 한 줄, 지금 쓰는 양만 막대다 — 홈의 카드와 같은 규칙이고 "할당"의 뜻도 같다.
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

import { ratioOf, meterLevel, type MeterRow, Tag, UsageMeter } from "@/components/UsageMeter";
import type { Fact, MeterParts } from "@/dashboard/texts";

/**
 * 값 ÷ 전체가 1을 넘을 때의 배수("×1.6"). 할당(있는 모든 VM)은 **중립**이다 — 꺼진 VM까지 더해 물리 용량을 넘는 것은 위험이
 * 아니다(색·세모 없음). 실행 중(`risk`)만 한도(공유 vCPU ×4, 메모리 ×1)에 가까울 때 주의·위험 색과 글이 붙는다.
 */
export function Ratio({ value, total, limit, risk }: NonNullable<Fact["ratio"]>) {
  const ratio = ratioOf(value, total);
  if (risk) {
    const row: MeterRow = { name: "", value, total, limit };
    return <Tag row={row} level={meterLevel(row)} short />;
  }
  if (!(ratio > 1 && Number.isFinite(ratio))) return null;
  return (
    <span data-ratio="neutral" className="text-xs font-normal text-muted-foreground">
      ×{ratio.toFixed(1)}
    </span>
  );
}

/**
 * 할당 값 글("3 / 8 vCPU")과 배수. 고정 값이라 막대가 아니라 숫자다. 분모(`total`)는 부르는 쪽이 준다 — 지금은 물리 용량(스레드·
 * 메모리·풀 크기)이지만 설정할 수 있는 오버커밋 비율이 생기면 "할당할 수 있는 양 = 물리 × 비율"을 그대로 넘기면 된다(글·배수 셈이
 * 분모의 뜻에 묶여 있지 않다). `risk`는 켜져 있는 VM의 값(실행 중)에만 준다.
 */
export function AllocValue({
  text,
  value,
  total,
  limit,
  risk = false,
}: {
  text: string;
  value: number;
  total: number;
  limit?: number;
  risk?: boolean;
}) {
  return (
    <>
      <span>{text}</span>
      <Ratio value={value} total={total} limit={limit} risk={risk} />
    </>
  );
}

/**
 * "초과" 꼬리표(계획 86): 켜기로 된 VM의 몫이 할당 가능(물리 × 배율)을 넘었다 — 서버의 `over_cpu`·`over_memory`. 배율을 낮췄거나
 * HA 비상 복구 뒤다. 도는 VM은 그대로이고 새 켜기만 막힌다(올리면·읽어 주면 그 뜻).
 */
export function OverTag({ label, compact = false }: { label?: string; compact?: boolean }) {
  const { t } = useTranslation();
  const hint = t("home.oc.overHint");
  return (
    <span
      data-over
      title={hint}
      className="inline-flex shrink-0 items-center gap-0.5 text-xs font-medium whitespace-nowrap text-danger-fg"
    >
      <TriangleAlert aria-hidden className="size-3" />
      {/* 휴대폰의 작은 카드(`compact`)는 세모만 — 글은 읽어 주기로 */}
      <span className={compact ? "max-md:sr-only" : undefined}>{label ?? t("home.oc.over")}</span>
      <span className="sr-only"> — {hint}</span>
    </span>
  );
}

/**
 * 한도 줄의 값(계획 86 — "할당 3 / 32 vCPU"): 넘으면 "초과", 아니면 한도(×1)에 가까울 때 주의·위험 글. `sub`는 옅은
 * 덧붙임("물리 8 × 4배").
 */
export function LimitValue({
  text,
  value,
  total,
  over,
  sub,
}: {
  text: string;
  value: number;
  total: number;
  over: boolean;
  sub?: string;
}) {
  return (
    <>
      <span>{text}</span>
      {over ? <OverTag /> : <Ratio value={value} total={total} limit={1} risk />}
      {sub && <span className="text-[11px] font-normal text-muted-foreground">{sub}</span>}
    </>
  );
}

/** 사실 하나의 값(글 + 초과·배수 + 알림 + 덧붙임) */
export function FactValue({ fact }: { fact: Fact }) {
  return (
    <>
      {fact.text}
      {fact.over ? <OverTag /> : fact.ratio && <Ratio {...fact.ratio} />}
      {fact.hint && (
        <span data-hint className="text-xs font-normal text-muted-foreground">
          · {fact.hint}
        </span>
      )}
      {fact.sub && (
        <span data-sub className="text-[11px] font-normal text-muted-foreground">
          {fact.sub}
        </span>
      )}
    </>
  );
}

export function MeterFacts({
  label,
  parts,
  size,
  hideLabel = false,
  note,
}: {
  /** 자원 이름("CPU", "풀 local") */
  label: string;
  parts: MeterParts;
  size?: "lg" | "sm";
  hideLabel?: boolean;
  /** 덧붙임 글(묶음의 것 뒤에) */
  note?: string;
}) {
  const notes = [parts.note, note].filter(Boolean).join(" · ");
  return (
    <div data-meter-facts className="flex min-w-0 flex-col gap-1.5">
      {!hideLabel && <span className="text-sm font-medium">{label}</span>}
      {parts.facts.length > 0 && (
        <dl aria-label={label} className="flex flex-wrap gap-x-5 gap-y-1">
          {parts.facts.map((fact) => (
            <div key={fact.name} data-fact={fact.name} className="flex items-baseline gap-1.5">
              <dt className="text-xs text-muted-foreground">{fact.name}</dt>
              <dd className="flex items-baseline gap-1 text-[13px] font-medium whitespace-nowrap tabular-nums">
                <FactValue fact={fact} />
              </dd>
            </div>
          ))}
        </dl>
      )}
      {parts.rows.length > 0 && (
        <UsageMeter hideLabel label={label} rows={parts.rows} size={size} />
      )}
      {notes && <span className="text-xs text-muted-foreground tabular-nums">{notes}</span>}
    </div>
  );
}
