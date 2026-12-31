import { useTranslation } from "react-i18next";

import { useAlerts } from "@/alerts/alerts";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import { ResizableSheetContent } from "@/components/ResizableSheet";
import {
  Sheet,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { setCenterOpen, useCenterOpen } from "@/tasks/center";
import { NotificationCenter } from "@/tasks/NotificationCenter";
import { useLongRunning, useNotices } from "@/tasks/unread";

const NO_TASKS: never[] = [];
const NO_ALERTS: never[] = [];

/**
 * 머리줄의 종(설계 §5.4, 대시보드 2차에서 다시 짬): 숫자는 **읽지 않은 알림**의 수다 — 실패한 작업, 울리기 시작한 경보, 내가
 * 시킨 오래 걸린 작업의 끝(`tasks/unread.ts`). 일이 생길 때마다 하나씩 오르고, 읽을 때(알림을 누르거나 "모두 읽음")만 준다.
 * 도는 작업은 숫자가 아니라 종 아래의 작은 고리다(3초 넘게 도는 것만 — 금방 끝나는 작업으로 깜박이지 않는다). 숫자 알약은 생길
 * 때 한 번만 부드럽게 나타나고(움직임 줄이기면 그것도 없음) 그 뒤로는 글자만 바뀐다. 누르거나 `Shift+N`이면 오른쪽에 작업·알림
 * 센터를 연다.
 */
export function NotificationBell() {
  const { t } = useTranslation();
  const open = useCenterOpen();
  const { user } = usePrincipal();
  const tasks = useList("task");
  const alerts = useAlerts();
  const notices = useNotices(
    tasks.data ?? NO_TASKS,
    alerts.data?.alerts ?? NO_ALERTS,
    user,
    tasks.isSuccess,
  );
  const running = useLongRunning(tasks.data ?? NO_TASKS);
  const unread = notices.unread.length;
  // 읽지 않은 것에 실패·위험 경보가 있으면 빨강, 아니면(오래 걸린 작업이 끝남·경고) 브랜드 색
  const urgent = notices.unread.some(
    (n) => n.kind === "task-failed" || n.alert?.severity === "critical",
  );
  const Icon = ACTION_ICONS.notifications;
  const label = [
    t("center.title"),
    unread > 0 && t("center.unreadCount", { count: unread }),
    running > 0 && t("center.runningCount", { count: running }),
  ]
    .filter(Boolean)
    .join(" — ");
  return (
    <Sheet open={open} onOpenChange={setCenterOpen}>
      <SheetTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className="relative"
          aria-label={label}
          aria-keyshortcuts="Shift+N"
          data-unread={unread}
          data-running={running}
        >
          <Icon />
          {unread > 0 && (
            <span
              aria-hidden
              data-bell-badge
              // 생길 때 한 번만 나타나는 움직임(그 뒤 숫자가 바뀌어도 다시 움직이지 않는다 — 같은 원소다)
              className={
                "absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full px-1 text-[10px] leading-none font-semibold tabular-nums motion-safe:animate-in motion-safe:duration-200 motion-safe:fade-in motion-safe:zoom-in-75 " +
                (urgent ? "bg-danger-fg text-background" : "bg-brand text-brand-foreground")
              }
            >
              {unread > 99 ? "99+" : unread}
            </span>
          )}
          {running > 0 && (
            // 진행 중: 조용한 작은 고리(숫자가 아니다). 움직임 줄이기면 멈춘 고리
            <span
              aria-hidden
              data-bell-running
              className="absolute right-1 bottom-1 size-2 rounded-full border-[1.5px] border-brand border-t-transparent motion-safe:animate-spin motion-safe:[animation-duration:1.4s]"
            />
          )}
        </Button>
      </SheetTrigger>
      <ResizableSheetContent name="center" className="gap-0">
        <SheetHeader>
          <SheetTitle>{t("center.title")}</SheetTitle>
          <SheetDescription>{t("center.description")}</SheetDescription>
        </SheetHeader>
        <NotificationCenter />
      </ResizableSheetContent>
    </Sheet>
  );
}
