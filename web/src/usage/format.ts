// 사용량 화면의 숫자·시각 꼴(설계 §10.2·§5.7): 고정폭 숫자, 큰 수는 묶음(12.4 M) + 풍선에 정확한 값, 시각은 연도 포함 절대
// 시각(`2026-12-03 14:00`, 이 브라우저 시간대 — 질의 `tz`도 이 시간대다). 장부 화면은 상대 시각을 쓰지 않는다.
const two = (n: number) => String(n).padStart(2, "0");

/** `2026-12-03 14:00`(이 브라우저 시간대, 24시간, 해는 늘) */
export function formatMinute(ms: number): string {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) {
    return "—";
  }
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** 정확한 값(묶음 기호의 풍선·표로 보기): 자리 묶음 `12,402,113`, 소수는 서버가 준 셋째 자리까지 */
export function formatExact(value: number, language: string): string {
  return value.toLocaleString(language, { maximumFractionDigits: 3 });
}

const UNITS: [number, string][] = [
  [1e12, "T"],
  [1e9, "G"],
  [1e6, "M"],
  [1e3, "K"],
];

/** 큰 수 묶음: 9,999까지는 그대로(자리 묶음), 그 위는 `12.4 M`·`3.1 G`(소수 한 자리) */
export function formatCompact(value: number, language: string): string {
  const abs = Math.abs(value);
  if (abs < 10_000) {
    return formatExact(Math.round(value * 10) / 10, language);
  }
  for (const [size, unit] of UNITS) {
    if (abs >= size) {
      return `${+(value / size).toFixed(1)} ${unit}`;
    }
  }
  return formatExact(value, language);
}

/** 시간·GiB·초 같은 소수 값: 10,000 아래는 소수 한 자리(`62.5`), 그 위는 묶음 */
export function formatAmount(value: number, language: string): string {
  if (Math.abs(value) >= 10_000) {
    return formatCompact(value, language);
  }
  return value.toLocaleString(language, { maximumFractionDigits: 1, minimumFractionDigits: 0 });
}

/** 덮음 비율(0~1) → `99.6 %` */
export function formatCoverage(ratio: number): string {
  return `${+(ratio * 100).toFixed(1)} %`;
}

/** 덮음이 이보다 낮으면 주의(설계 §5.6 `partial`) */
export const COVERAGE_WARN = 0.99;

/** 주의할 덮음인지: 돌던 시간이 있는데 측정이 99 %를 덮지 못했다 */
export function coverageLow(row: { coverage: number; running_ms: number }): boolean {
  return row.running_ms > 0 && row.coverage < COVERAGE_WARN;
}
