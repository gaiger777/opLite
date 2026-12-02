import { cn } from "cn";
import type { ReactNode } from "react";

/** 사실 하나. `label`은 읽어 주기·풍선 이름이고, `showLabel`이면 값 앞에 작게 보인다("폴더 /prod"). */
export interface Fact {
  label: string;
  value: ReactNode;
  showLabel?: boolean;
}

/**
 * 상세 머리의 사실 한 줄(계획 85 틀 T2 — 요약 카드 줄 대신): "svc01 · 1 vCPU · 512 MiB · 192.168.0.51 · 폴더 /prod".
 * 값이 없는(`null`·`undefined`·`false`·빈 글) 사실은 건너뛴다. 좁으면 줄을 바꾸고 값 하나는 꺾지 않는다.
 */
export function FactsLine({ facts, className }: { facts: readonly Fact[]; className?: string }) {
  const shown = facts.filter(
    (f) => f.value !== null && f.value !== undefined && f.value !== false && f.value !== "",
  );
  if (shown.length === 0) {
    return null;
  }
  return (
    <dl
      data-slot="facts-line"
      className={cn(
        "flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted-foreground",
        className,
      )}
    >
      {shown.map((fact, i) => (
        <div key={fact.label} className="flex min-w-0 items-center gap-x-2">
          {i > 0 && <span aria-hidden>·</span>}
          <dt className={fact.showLabel ? "shrink-0 text-xs" : "sr-only"}>{fact.label}</dt>
          <dd
            title={fact.showLabel ? undefined : fact.label}
            className="min-w-0 truncate text-foreground tabular-nums"
          >
            {fact.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}
