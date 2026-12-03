/** UUIDv7 id에 담긴 생성 시각. 리소스 id는 만들 때의 시각을 담는다. */
export function uuidTime(id: string): Date {
  return new Date(parseInt(id.replace(/-/g, "").slice(0, 12), 16));
}

/** 날짜와 시각. 연도는 늘 네 자리다(`short`는 두 자리). */
export function formatTime(date: Date, language: string): string {
  return date.toLocaleString(language, { dateStyle: "medium", timeStyle: "medium" });
}

const two = (n: number) => String(n).padStart(2, "0");

/**
 * 정확한 시각 `2026-12-02 20:41:07`(이 브라우저의 시간대, 24시간, 해는 늘 — 2026-12-03 사용자). 제품 전체의
 * 목록·카드·홈·알림 서랍이 이 한 꼴을 쓴다 — "방금"·"8일 전" 같은 상대 낱말 대신(사용자: "방금 말고 정확한 데이터"). 시간이
 * 흐른다고 글이 바뀌지 않고 언어와도 상관없다. 자릿수가 늘 같아 고정폭 숫자(`tabular-nums`)로 두면 열 폭이 흔들리지 않는다.
 * 긴 날짜(시간대 — `formatTime`)는 풍선에 둔다(`components/Stamp`). 읽을 수 없는 시각은 "—".
 */
export function formatStamp(date: Date): string {
  if (Number.isNaN(date.getTime())) {
    return "—";
  }
  const day = `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
  const time = `${two(date.getHours())}:${two(date.getMinutes())}:${two(date.getSeconds())}`;
  return `${day} ${time}`;
}

const RELATIVE = new Map<string, Intl.RelativeTimeFormat>();

/**
 * 상대 시각("12초 전", "3분 전", "2 hr. ago", "3개월 전" — 언어의 관례). 목록은 이것으로 보이고 절대 시각은 `title`에 둔다
 * (계획 85 — 상세·서랍·감사 로그는 절대 시각). `now`는 ms(`useNow`), 앞날의 시각은 "0초 전"이다. 달은 30일, 해는 365일로 센다.
 * 목록의 줄마다 부르므로 언어별 형식기는 한 번만 만든다.
 */
export function formatRelative(date: Date, now: number, language: string): string {
  let fmt = RELATIVE.get(language);
  if (!fmt) {
    fmt = new Intl.RelativeTimeFormat(language, { numeric: "always", style: "short" });
    RELATIVE.set(language, fmt);
  }
  const secs = Math.max(0, Math.round((now - date.getTime()) / 1000));
  if (secs < 60) return fmt.format(-secs, "second");
  if (secs < 3600) return fmt.format(-Math.floor(secs / 60), "minute");
  if (secs < 86400) return fmt.format(-Math.floor(secs / 3600), "hour");
  const days = Math.floor(secs / 86400);
  if (days < 30) return fmt.format(-days, "day");
  if (days < 365) return fmt.format(-Math.floor(days / 30), "month");
  return fmt.format(-Math.floor(days / 365), "year");
}

/**
 * 앞날·지난 시각을 지금에서 잰 말("4시간 후", "in 3 min", "2일 전"). 절대 시각(`Stamp`)의 풍선에 둔다 — 다음 실행처럼 앞날의
 * 시각에 쓴다(`formatRelative`는 지난 시각만). 단위는 `formatRelative`와 같다.
 */
export function formatFromNow(date: Date, now: number, language: string): string {
  const diff = date.getTime() - now;
  if (diff <= 0) {
    return formatRelative(date, now, language);
  }
  const fmt = new Intl.RelativeTimeFormat(language, { numeric: "always", style: "short" });
  const secs = Math.round(diff / 1000);
  if (secs < 60) return fmt.format(secs, "second");
  if (secs < 3600) return fmt.format(Math.floor(secs / 60), "minute");
  if (secs < 86400) return fmt.format(Math.floor(secs / 3600), "hour");
  const days = Math.floor(secs / 86400);
  if (days < 30) return fmt.format(days, "day");
  if (days < 365) return fmt.format(Math.floor(days / 30), "month");
  return fmt.format(Math.floor(days / 365), "year");
}

/** 이 브라우저의 시간대 이름(`GMT+9`, `UTC` …). 시각 옆에 붙여 어느 시간대인지 보인다. */
export function zoneName(date: Date, language: string): string {
  const part = new Intl.DateTimeFormat(language, { timeZoneName: "short" })
    .formatToParts(date)
    .find((p) => p.type === "timeZoneName");
  return part?.value ?? "";
}

/**
 * 이 브라우저의 시간대로 날짜·시각과 시간대 이름(`2026. 12. 30. 오후 11:59 GMT+9`). 백업 잠금·저장소 서랍(계획 78 리뷰 1)처럼
 * 한 화면의 시각을 모두 같은 시간대로 보일 때 쓴다.
 */
export function formatZoned(date: Date, language: string): string {
  const text = date.toLocaleString(language, { dateStyle: "medium", timeStyle: "short" });
  return `${text} ${zoneName(date, language)}`.trim();
}

/** 날짜만(만료일 등). 서버·oplctl처럼 UTC 날짜다. */
export function formatDate(date: Date, language: string): string {
  return date.toLocaleDateString(language, { dateStyle: "medium", timeZone: "UTC" });
}

/** MiB를 읽기 좋게: 512 MiB, 4 GiB */
export function formatMib(mib: number): string {
  return mib >= 1024 && mib % 1024 === 0 ? `${mib / 1024} GiB` : `${mib} MiB`;
}

/** 바이트 수를 1024 단위로 소수 한 자리까지: 512 MiB, 1.5 GiB */
export function formatBytes(bytes: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = bytes;
  let unit = 0;
  // 반올림해서 1024가 되어도 다음 단위로 넘긴다(1024 KiB가 아니라 1 MiB).
  while (+value.toFixed(1) >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${+value.toFixed(1)} ${units[unit]}`;
}

/** 노드 용량처럼 GiB로 나누어떨어지지 않는 크기: 1.5 GiB, 15.5 GiB */
export function formatCapacity(mib: number): string {
  return mib >= 1024 ? `${+(mib / 1024).toFixed(1)} GiB` : `${mib} MiB`;
}
