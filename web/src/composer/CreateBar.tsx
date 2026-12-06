// 만들기 줄(만들기 개편 설계 §4.1 — VM 빌더에서 옮김): 실패 알림, 흐름의 곁 칸(VM "만든 뒤 켜기", 작성기 "만든 뒤"), 만들기 단추
// (늘 보이고 눌림 — 막는 문제가 있으면 누를 때 첫 문제로), 막은 까닭(누르면 그 패널). ⌘/Ctrl+Enter는 `useCreateKey`.
import { type ReactNode, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function CreateBar({
  failure,
  blocked,
  onBlocked,
  onCreate,
  busy = false,
  extra,
  label,
  busyLabel,
  fixed = false,
  className,
}: {
  failure: string | null;
  /** 만들기를 막은 첫 문제의 글(만들기를 누른 뒤에만) */
  blocked: string | null;
  onBlocked(): void;
  onCreate(): void;
  busy?: boolean;
  /** 단추 왼쪽 곁 칸 */
  extra?: ReactNode;
  /** 단추 글(기본 "만들기") */
  label?: string;
  /** 일하는 동안 단추 글(기본 "만드는 중…") */
  busyLabel?: string;
  /** 아래 고정 띠(단추가 늘어나지 않음) */
  fixed?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <div className={cn("cx-bar flex flex-col gap-2 border-t bg-card pt-3", className)}>
      {failure && (
        <p role="alert" className="text-sm text-destructive">
          {failure}
        </p>
      )}
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">{extra}</div>
        <Button type="button" className={cn(!fixed && "flex-1")} disabled={busy} onClick={onCreate}>
          {busy ? (busyLabel ?? t("composer.create.creating")) : (label ?? t("common.create"))}
        </Button>
      </div>
      {blocked && (
        <button
          type="button"
          className="text-left text-xs text-destructive underline"
          onClick={onBlocked}
        >
          {t("composer.create.blocked", { reason: blocked })}
        </button>
      )}
    </div>
  );
}

/** ⌘/Ctrl+Enter(입력 칸 안에서도)에 `create`를 부른다(늘 마지막에 그린 것). */
export function useCreateKey(create: () => void, enabled = true): void {
  const ref = useRef(create);
  useEffect(() => {
    ref.current = create;
  });
  useEffect(() => {
    if (!enabled) {
      return;
    }
    const key = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && !e.defaultPrevented) {
        e.preventDefault();
        ref.current();
      }
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [enabled]);
}
