// 연결 만들기 카드(CX-8)의 확인 칩: 지문을 견주어 보았다는 확인·VDDK 켜기 같은 예/아니오 하나. 체크 상자처럼 읽히는(`role="checkbox"`)
// 칩 단추다 — Radix 체크 상자를 쓰면 이 늦은 조각이 첫 화면 조각의 Radix 공통 몫을 따로 떼어 내 첫 화면이 커진다.
import { Check } from "lucide-react";

import { cn } from "@/lib/utils";

export function ConfirmChip({
  id,
  checked,
  onChange,
  describedBy,
  children,
}: {
  id: string;
  checked: boolean;
  onChange(checked: boolean): void;
  describedBy?: string;
  children: React.ReactNode;
}) {
  return (
    <button
      id={id}
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-describedby={describedBy}
      onClick={() => onChange(!checked)}
      className={cn(
        "inline-flex max-w-full items-start gap-2 rounded-lg border px-2.5 py-1.5 text-left text-sm leading-snug outline-none hover:bg-accent focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50",
        checked && "border-primary bg-primary/5",
      )}
    >
      <span
        aria-hidden
        className={cn(
          "mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-[4px] border border-input",
          checked && "border-primary bg-primary text-primary-foreground",
        )}
      >
        {checked && <Check className="size-3.5" />}
      </span>
      <span>{children}</span>
    </button>
  );
}

/** 빠른 카드 입력 칸: 위끝을 맞춘 격자(공유 카드의 줄은 아래끝 맞춤이라 설명 길이가 다르면 칸이 들쭉날쭉하다). 한 줄 전체는 `col-span-full`. */
export const FIELDS = "grid items-start gap-3 sm:grid-cols-[repeat(auto-fit,minmax(13rem,1fr))]";
