import { cn } from "cn";
import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { StepId } from "@/migrate/sources";

/**
 * 마법사 단계 표시(시안 `migrate-1440`): 번호 동그라미 · 이름 · 잇는 선. 지금 단계는 브랜드 색, 지난 단계는 체크. 휴대폰 폭은
 * 지금 단계 이름만 보인다(나머지는 번호와 화면 낭독기 이름).
 */
export function WizardSteps<S extends string = StepId>({
  steps,
  current,
  label,
  name,
}: {
  steps: readonly S[];
  current: number;
  /** 단계 줄의 이름(기본: 이전 마법사의 "단계") */
  label?: string;
  /** 단계 이름(기본: 이전 마법사의 `migrations.step.*` — 다른 마법사는 자기 문구를 준다, 예: DR 새 계획) */
  name?: (step: S) => string;
}) {
  const { t } = useTranslation();
  return (
    <ol
      aria-label={label ?? t("migrations.wizard.steps")}
      className="flex items-center gap-2 text-sm"
    >
      {steps.map((step, i) => {
        const now = i === current;
        const done = i < current;
        return (
          <li
            key={step}
            aria-current={now ? "step" : undefined}
            className={cn(
              "flex items-center gap-2",
              !now && "min-w-0",
              i < steps.length - 1 && "flex-1",
            )}
          >
            <span
              aria-hidden
              className={cn(
                "grid size-6 shrink-0 place-items-center rounded-full border text-xs font-medium tabular-nums",
                now && "border-brand bg-brand text-brand-foreground",
                done && "border-brand text-brand",
                !now && !done && "text-muted-foreground",
              )}
            >
              {done ? <Check className="size-3.5" /> : i + 1}
            </span>
            <span
              className={cn(
                // 지금 단계 이름은 줄이지 않는다(휴대폰 폭에서 한 글자로 잘리지 않게)
                now
                  ? "shrink-0 font-medium whitespace-nowrap"
                  : "truncate text-muted-foreground max-md:sr-only",
              )}
            >
              {name ? name(step) : t(`migrations.step.${step}`)}
            </span>
            {i < steps.length - 1 && <span aria-hidden className="h-px min-w-3 flex-1 bg-border" />}
          </li>
        );
      })}
    </ol>
  );
}

/** 마법사 아래 단추 줄(위 경계선 · 오른쪽 맞춤) */
export function WizardActions({ children }: { children: React.ReactNode }) {
  return <div className="flex flex-wrap justify-end gap-2 border-t pt-4">{children}</div>;
}
