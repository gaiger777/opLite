// 요청 보기(만들기 개편 설계 §4.1 — VM 빌더에서 옮김): 만들기가 보낼 요청 그대로(JSON, CLI가 있는 흐름은 CLI 탭 — 비밀은 흐름의
// `mask`로 가린 뒤), 복사. 고른 탭은 사용자 설정(`pref`)에 남는다.
import { useId, useState } from "react";

import { usePrincipal } from "@/auth/AuthProvider";
import { CopyButton } from "@/components/CopyButton";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { cn } from "@/lib/utils";

export interface CodeTab {
  id: string;
  label: string;
  text: string;
  copyLabel: string;
}

/** 오른쪽 서랍. 탭이 둘 이상이면 탭 줄(←·→로 옮김) */
export function CodeSheet({
  title,
  description,
  tabs,
  pref,
  onClose,
}: {
  title: string;
  description: string;
  tabs: readonly CodeTab[];
  /** 고른 탭을 남길 사용자 설정 열쇠 */
  pref: string;
  onClose(): void;
}) {
  const { user } = usePrincipal();
  const base = useId();
  const [tab, setTab] = useState(() => {
    const saved = readUserPref(user, pref);
    return tabs.find((x) => x.id === saved)?.id ?? tabs[0]!.id;
  });
  const choose = (x: string) => {
    setTab(x);
    writeUserPref(user, pref, x);
  };
  const at = Math.max(
    0,
    tabs.findIndex((x) => x.id === tab),
  );
  const now = tabs[at]!;
  const tabId = (x: string) => `${base}-tab-${x}`;
  return (
    <Sheet open onOpenChange={(o) => !o && onClose()}>
      <SheetContent size="lg" side="right" className="flex flex-col gap-3 p-4">
        <SheetTitle>{title}</SheetTitle>
        <SheetDescription>{description}</SheetDescription>
        {tabs.length > 1 && (
          <div
            role="tablist"
            aria-label={title}
            className="inline-flex self-start rounded-lg border p-0.5 text-sm"
            onKeyDown={(e) => {
              const dir = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
              if (dir) {
                const next = tabs[(at + dir + tabs.length) % tabs.length]!.id;
                choose(next);
                document.getElementById(tabId(next))?.focus();
              }
            }}
          >
            {tabs.map((x) => (
              <button
                key={x.id}
                type="button"
                role="tab"
                id={tabId(x.id)}
                aria-selected={x.id === now.id}
                aria-controls={`${base}-panel`}
                tabIndex={x.id === now.id ? 0 : -1}
                onClick={() => choose(x.id)}
                className={cn(
                  "rounded-md px-3 py-1",
                  x.id === now.id ? "bg-muted font-medium" : "text-muted-foreground",
                )}
              >
                {x.label}
              </button>
            ))}
          </div>
        )}
        <div
          role={tabs.length > 1 ? "tabpanel" : undefined}
          id={`${base}-panel`}
          aria-labelledby={tabs.length > 1 ? tabId(now.id) : undefined}
          className="flex min-h-0 flex-1 flex-col gap-2"
        >
          <CopyButton text={now.text} label={now.copyLabel} />
          <pre className="min-h-0 flex-1 overflow-auto rounded-md border bg-muted p-2 text-xs">
            {now.text}
          </pre>
        </div>
      </SheetContent>
    </Sheet>
  );
}
