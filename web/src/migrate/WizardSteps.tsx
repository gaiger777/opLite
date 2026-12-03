import { cn } from "cn";
import { Check, ChevronRight } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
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

/**
 * 마법사 한 단계의 폼(대화상자 `FormDialog`와 같은 약속을 화면 안에서): 보내는 동안 입력을 막고, 실패하면 서버의 오류를 폼
 * 위에 보인다. `onSubmit`이 false를 돌려주면 이 단계에 머문다. 아래 단추는 "뒤로"(`onBack`)와 다음 단계.
 */
export function StepForm({
  title,
  description,
  submitLabel,
  submitDisabled = false,
  onBack,
  onClose,
  onSubmit,
  children,
}: {
  title: string;
  description?: string;
  submitLabel: string;
  submitDisabled?: boolean;
  onBack(): void;
  /** 다 보냈을 때(`onSubmit`이 false가 아니면) */
  onClose(): void;
  onSubmit(): Promise<boolean | void>;
  children: React.ReactNode;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (inFlight.current) {
      return;
    }
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      if ((await onSubmit()) !== false) {
        onClose();
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }

  return (
    <form
      noValidate
      aria-labelledby="migrate-step-title"
      onSubmit={(e) => void submit(e)}
      className="flex min-w-0 flex-col gap-4"
    >
      <div className="flex flex-col gap-1">
        <h2 id="migrate-step-title" className="text-base font-semibold">
          {title}
        </h2>
        {description && <p className="text-sm text-muted-foreground">{description}</p>}
      </div>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <fieldset disabled={busy} className="flex max-w-3xl min-w-0 flex-col gap-4">
        {children}
      </fieldset>
      <WizardActions>
        <Button type="button" variant="outline" disabled={busy} onClick={onBack}>
          {t("migrations.wizard.back")}
        </Button>
        <Button type="submit" disabled={busy || submitDisabled}>
          {submitLabel}
          <ChevronRight />
        </Button>
      </WizardActions>
    </form>
  );
}

/** 마법사 아래 단추 줄(위 경계선 · 오른쪽 맞춤) */
export function WizardActions({ children }: { children: React.ReactNode }) {
  return <div className="flex flex-wrap justify-end gap-2 border-t pt-4">{children}</div>;
}
