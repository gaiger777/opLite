// 유휴 세션 끊기(계획 127): 사용자 입력이 정책(`whoami.session_idle_minutes`)만큼 없으면 로그아웃한다. 1분 남으면 묻는다
// ("계속 쓰기"·"로그아웃"). 입력이 있는 동안은 5분마다 `whoami`를 불러 서버의 세션도 살아 있게 한다(자동 새로 고침이 없는
// 화면에서도). 서버도 같은 한도로 세션을 끊으므로 이 화면이 꺼져 있어도 세션은 끝난다.
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { isIdle, lastActivity, markActive } from "@/auth/activity";
import { useAuth } from "@/auth/AuthProvider";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";

/** 끝나기 이만큼 전에 묻는다(ms) */
export const WARN_BEFORE_MS = 60_000;
/** 입력이 있는 동안 서버 세션을 이만큼마다 살린다(ms) */
const KEEPALIVE_MS = 5 * 60_000;
const TICK_MS = 1_000;
/** 로그인 화면이 "오래 쓰지 않아 로그아웃했다"고 알리는 표시(sessionStorage) */
export const IDLE_LOGOUT_KEY = "orbivisor.idleLogout";

export function IdleGuard() {
  const { t } = useTranslation();
  const { principal, logout } = useAuth();
  const minutes = principal?.session_idle_minutes ?? 0;
  const [left, setLeft] = useState<number | null>(null);
  const kept = useRef(0);

  useEffect(() => {
    if (minutes <= 0) {
      return;
    }
    const limit = minutes * 60_000;
    kept.current = Date.now();
    const tick = () => {
      const now = Date.now();
      const remaining = limit - (now - lastActivity());
      if (remaining <= 0) {
        sessionStorage.setItem(IDLE_LOGOUT_KEY, "1");
        void logout();
        return;
      }
      setLeft(remaining <= WARN_BEFORE_MS ? remaining : null);
      if (!isIdle(now) && now - kept.current >= KEEPALIVE_MS) {
        kept.current = now;
        void call(api.GET("/auth/whoami")).catch(() => {});
      }
    };
    tick();
    const timer = window.setInterval(tick, TICK_MS);
    return () => window.clearInterval(timer);
  }, [minutes, logout]);

  if (left === null) {
    return null;
  }
  const seconds = Math.max(1, Math.ceil(left / 1000));
  return (
    <AlertDialog open>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("idle.title")}</AlertDialogTitle>
          <AlertDialogDescription>
            {t("idle.description", { count: seconds })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel onClick={() => void logout()}>{t("idle.logout")}</AlertDialogCancel>
          <AlertDialogAction
            onClick={() => {
              markActive();
              kept.current = Date.now();
              setLeft(null);
              void call(api.GET("/auth/whoami")).catch(() => {});
            }}
          >
            {t("idle.stay")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
