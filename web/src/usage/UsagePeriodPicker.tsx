import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  NativeSelect,
  NativeSelectOptGroup,
  NativeSelectOption,
} from "@/components/ui/native-select";
import {
  CALENDAR,
  ROLLING,
  type FixedPeriod,
  type Period,
  type UsagePeriodHead,
} from "@/usage/api";
import { formatMinute } from "@/usage/format";

const two = (n: number) => String(n).padStart(2, "0");

/** ms → `datetime-local` 값(이 브라우저 시간대, 분까지) */
export function localInput(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** `datetime-local` 값 → ms(이 브라우저 시간대). 읽을 수 없으면 NaN */
export function inputMs(value: string): number {
  return value ? new Date(value).getTime() : Number.NaN;
}

/**
 * 고른 창 한 줄(설계 §10.2 — 장부 화면은 늘 연도 포함 절대 시각): `2026-12-01 00:00 ~ 2026-12-03 14:27 (Asia/Seoul)`. 사용 카운터는
 * 정시 칸이라 그 창이 다르면(롤링 기간·정시가 아닌 시간대) 풍선에 실제 창을 적는다.
 */
export function PeriodWindow({ head }: { head: UsagePeriodHead }) {
  const { t } = useTranslation();
  const differs = head.window.from_ms !== head.from_ms || head.window.until_ms !== head.until_ms;
  return (
    <p
      data-slot="usage-window"
      className="text-sm whitespace-nowrap text-muted-foreground tabular-nums max-sm:whitespace-normal"
      title={
        differs
          ? t("usage.period.usageWindow", {
              from: formatMinute(head.window.from_ms),
              until: formatMinute(head.window.until_ms),
            })
          : undefined
      }
    >
      {t("usage.period.window", {
        from: formatMinute(head.from_ms),
        until: formatMinute(head.until_ms),
        tz: head.tz,
      })}
    </p>
  );
}

/**
 * 사용량 기간 고르기(설계 §10.2): 지난 1시간·1일·1주·1달·1년(지금 끝) / 오늘·어제·이번 주·지난주·이번 달·지난달·올해·작년 /
 * 사용자 지정(날짜·시각, 연도 포함 — 이 브라우저 시간대). 사용자 지정은 "적용"을 눌러야 질의한다(치는 동안 묻지 않게).
 */
export function UsagePeriodPicker({
  value,
  onChange,
}: {
  value: Period;
  onChange(period: Period): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const [custom, setCustom] = useState(value.id === "custom");
  // 처음 펼친 사용자 지정의 값: 지난 7일
  const [from, setFrom] = useState(() =>
    localInput(value.id === "custom" ? value.from : Date.now() - 7 * 86_400_000),
  );
  const [until, setUntil] = useState(() =>
    localInput(value.id === "custom" ? value.until : Date.now()),
  );
  const start = inputMs(from);
  const end = inputMs(until);
  const bad = !(Number.isFinite(start) && Number.isFinite(end) && end > start);
  const option = (p: FixedPeriod | "custom") => (
    <NativeSelectOption key={p} value={p}>
      {t(`usage.period.names.${p}`)}
    </NativeSelectOption>
  );
  return (
    <div className="flex flex-wrap items-end gap-2">
      <div className="flex flex-col gap-1">
        <Label htmlFor={`${id}-period`} className="text-xs text-muted-foreground">
          {t("usage.period.label")}
        </Label>
        <NativeSelect
          id={`${id}-period`}
          value={custom ? "custom" : value.id}
          onChange={(e) => {
            const next = e.target.value as FixedPeriod | "custom";
            if (next === "custom") {
              setCustom(true);
              return;
            }
            setCustom(false);
            onChange({ id: next });
          }}
        >
          <NativeSelectOptGroup label={t("usage.period.rolling")}>
            {ROLLING.map(option)}
          </NativeSelectOptGroup>
          <NativeSelectOptGroup label={t("usage.period.calendar")}>
            {CALENDAR.map(option)}
          </NativeSelectOptGroup>
          {option("custom")}
        </NativeSelect>
      </div>
      {custom && (
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (!bad) {
              onChange({ id: "custom", from: start, until: end });
            }
          }}
        >
          <div className="flex flex-col gap-1">
            <Label htmlFor={`${id}-from`} className="text-xs text-muted-foreground">
              {t("usage.period.from")}
            </Label>
            <Input
              id={`${id}-from`}
              type="datetime-local"
              value={from}
              onChange={(e) => setFrom(e.target.value)}
              className="w-auto tabular-nums"
              aria-invalid={bad || undefined}
            />
          </div>
          <div className="flex flex-col gap-1">
            <Label htmlFor={`${id}-until`} className="text-xs text-muted-foreground">
              {t("usage.period.until")}
            </Label>
            <Input
              id={`${id}-until`}
              type="datetime-local"
              value={until}
              onChange={(e) => setUntil(e.target.value)}
              className="w-auto tabular-nums"
              aria-invalid={bad || undefined}
              aria-describedby={bad ? `${id}-bad` : undefined}
            />
          </div>
          <Button type="submit" variant="outline" disabled={bad}>
            {t("usage.period.apply")}
          </Button>
          {bad && (
            <p id={`${id}-bad`} role="alert" className="basis-full text-xs text-destructive">
              {t("usage.period.badRange")}
            </p>
          )}
        </form>
      )}
    </div>
  );
}
