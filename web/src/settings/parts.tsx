import { cn } from "cn";
import { useId } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { useUnsaved } from "@/settings/draft";

/**
 * 설정 카드(설계 §6): 머리(이름·보조 설명·"저장 안 함" 배지·동작)와 줄들. `id`는 목차·찾기가 가는 곳(`card-<id>`)이고
 * 저장 막대의 카드 id다.
 */
export function SettingsCard({
  id,
  title,
  sub,
  actions,
  alert,
  children,
}: {
  id: string;
  title: string;
  sub?: string;
  actions?: React.ReactNode;
  /** 카드 위의 오류·알림(저장 실패 등) */
  alert?: React.ReactNode;
  children: React.ReactNode;
}) {
  const { t } = useTranslation();
  const unsaved = useUnsaved(id);
  return (
    <section
      id={`card-${id}`}
      aria-labelledby={`card-${id}-title`}
      data-settings-card={id}
      className="scroll-mt-4 overflow-hidden rounded-xl bg-card text-sm text-card-foreground shadow-sm ring-1 ring-border"
    >
      <div className="flex min-h-12 flex-wrap items-center gap-x-2 gap-y-1 border-b px-4 py-2.5 sm:px-[18px]">
        <h2 id={`card-${id}-title`} className="text-sm font-semibold">
          {title}
        </h2>
        {sub && <span className="text-xs text-muted-foreground">{sub}</span>}
        <span className="flex-1" />
        {unsaved && <Pill tone="warning">{t("settingsUi.unsaved")}</Pill>}
        {actions}
      </div>
      {alert && <div className="border-b px-4 py-3 sm:px-[18px]">{alert}</div>}
      <div className="divide-y">{children}</div>
    </section>
  );
}

/** 값 옆 배지: 기본값(회색)·권장(초록)·저장 안 함(노랑) */
export function Pill({
  tone,
  children,
}: {
  tone: "neutral" | "success" | "warning" | "brand";
  children: React.ReactNode;
}) {
  return (
    <span
      className={cn(
        "inline-flex h-5 shrink-0 items-center rounded-full px-2 text-xs font-medium whitespace-nowrap",
        tone === "neutral" && "bg-muted text-muted-foreground",
        tone === "success" && "bg-success-soft text-success-fg",
        tone === "warning" && "bg-warning-soft text-warning-fg",
        tone === "brand" && "bg-brand-soft text-brand-fg",
      )}
    >
      {children}
    </span>
  );
}

/** 기본값이 있는 줄의 배지: 기본값(회색)·권장(초록)·바꿈(브랜드 — 기본값과 다름, 계획 110-9). 기본값이 없는 줄은 없음. */
export type ValueKind = "default" | "recommended" | "changed";

/** 값이 기본값·권장·바꿈이면 그 배지 */
export function ValueBadge({ kind }: { kind?: ValueKind | undefined }) {
  const { t } = useTranslation();
  if (!kind) {
    return null;
  }
  return (
    <Pill tone={kind === "recommended" ? "success" : kind === "changed" ? "brand" : "neutral"}>
      {t(`settingsUi.${kind}`)}
    </Pill>
  );
}

/**
 * 카드 안 한 줄(설계 §6): 왼쪽 이름(굵게)·한 줄 설명, 오른쪽 현재 값·배지와 "바꾸기"(그 자리 펼침) 또는 스위치.
 * 펼치면 `children`(입력)이 줄 아래에 나온다. `id`는 설정 찾기가 가는 곳(`data-setting`)이다.
 */
export function SettingRow({
  id,
  name,
  description,
  value,
  badge,
  control,
  open,
  onOpenChange,
  canChange = false,
  children,
}: {
  id: string;
  name: string;
  description?: string;
  /** 오른쪽 현재 값(고칠 값이 있으면 그 값) */
  value?: React.ReactNode;
  /** 기본값이 있는 줄이면 기본값·권장·바꿈 — "바꾼 것만"은 `changed` 줄만 보인다 */
  badge?: ValueKind | undefined;
  /** "바꾸기" 대신 오른쪽에 둘 입력(스위치) */
  control?: React.ReactNode;
  open?: boolean;
  onOpenChange?(open: boolean): void;
  /** "바꾸기"를 보일지(쓸 수 있는 사용자) */
  canChange?: boolean;
  /** 펼친 입력, 또는 늘 보이는 줄 아래 내용(선택 카드) */
  children?: React.ReactNode;
}) {
  const { t } = useTranslation();
  const auto = useId();
  const nameId = `setting-${id}-name`;
  const bodyId = `${auto}-body`;
  const toggle = onOpenChange !== undefined;
  const shown = toggle ? open : children !== undefined;
  return (
    <div
      data-setting={id}
      data-setting-changed={badge === "changed" ? "" : undefined}
      className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1 px-4 py-3.5 transition-shadow data-found:ring-2 data-found:ring-brand data-found:ring-inset sm:px-[18px]"
    >
      <div className="flex min-w-0 flex-col gap-0.5">
        <span id={nameId} data-setting-name="" className="text-[13.5px] font-medium">
          {name}
        </span>
        {description && (
          <span data-setting-description="" className="text-[12.5px] text-muted-foreground">
            {description}
          </span>
        )}
      </div>
      <div className="flex flex-wrap items-center justify-end gap-2 text-[13px]">
        {value !== undefined && (
          // 긴 값(보고 받을 주소)이 휴대폰에서 이름 칸을 누르지 않게 자른다.
          <span
            title={typeof value === "string" ? value : undefined}
            className="max-w-36 truncate tabular-nums sm:max-w-72"
          >
            {value}
          </span>
        )}
        <ValueBadge kind={badge} />
        {control}
        {toggle && canChange && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-expanded={open}
            aria-controls={bodyId}
            aria-label={t(open ? "settingsUi.closeOf" : "settingsUi.changeOf", { name })}
            onClick={() => onOpenChange(!open)}
          >
            {t(open ? "settingsUi.close" : "settingsUi.change")}
          </Button>
        )}
      </div>
      {toggle && !shown && <div id={bodyId} hidden />}
      {shown && (
        <div id={bodyId} className="col-span-2 mt-2 flex min-w-0 flex-col gap-3">
          {children}
        </div>
      )}
    </div>
  );
}

export interface Choice<T extends string> {
  value: T;
  label: string;
  description: string;
  disabled?: boolean;
}

/** 고를 것이 셋 이하일 때의 선택 카드(라디오 묶음 — 설계 §6 "업데이트 채널") */
export function ChoiceCards<T extends string>({
  name,
  labelledBy,
  describedBy,
  value,
  choices,
  disabled,
  onChange,
}: {
  name: string;
  labelledBy: string;
  describedBy?: string;
  value: T;
  choices: Choice<T>[];
  disabled?: boolean;
  onChange(value: T): void;
}) {
  return (
    <div
      role="radiogroup"
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      className="grid grid-cols-1 gap-2 sm:grid-cols-3"
    >
      {choices.map((choice) => {
        const off = disabled || choice.disabled;
        return (
          <label
            key={choice.value}
            className={cn(
              "flex cursor-pointer flex-col gap-0.5 rounded-lg border border-input px-3 py-2.5 text-[12.5px] text-muted-foreground",
              "has-checked:border-brand has-checked:ring-3 has-checked:ring-brand/20 has-focus-visible:outline-2 has-focus-visible:outline-ring",
              off && "cursor-not-allowed opacity-60",
            )}
          >
            <input
              type="radio"
              name={name}
              value={choice.value}
              checked={value === choice.value}
              disabled={off}
              onChange={() => onChange(choice.value)}
              className="sr-only"
            />
            <span className="text-[13.5px] font-medium text-foreground">{choice.label}</span>
            <span>{choice.description}</span>
          </label>
        );
      })}
    </div>
  );
}
