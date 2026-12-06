import RFB from "@novnc/novnc";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import type { Vm } from "@/api/types";
import { Button } from "@/components/ui/button";
import { keyEvents } from "@/vms/keysyms";

type State = "connecting" | "connected" | "failed";

/** 한 번에 입력할 최대 글자 수 */
export const PASTE_LIMIT = 4096;

/**
 * 콘솔 WebSocket 주소. 원격 범위(계획 90-4)면 이 클러스터의 콘솔 중계다(`api/client.ts`의 `wsUrl`과 같은 꼴 — noVNC 조각이
 * API 클라이언트 모듈을 가져오지 않게 여기서 짓는다).
 */
export function consoleUrl(vm: Vm, remote: string | null = null) {
  const scheme = window.location.protocol === "https:" ? "wss" : "ws";
  const base = remote ? `/api/v1/remotes/${encodeURIComponent(remote)}/api` : "/api/v1";
  return `${scheme}://${window.location.host}${base}/vms/${encodeURIComponent(vm.id)}/console`;
}

/**
 * VM 화면(VNC). API가 WebSocket으로 RFB를 그대로 넘기므로 noVNC가 곧바로 붙는다. 세션 쿠키는 같은
 * 출처라 브라우저가 붙인다. 연결이 끊기면 다시 연결 버튼을 보여 준다. `preview`면 화면만 작게 보인다(보기 전용 — VM 개요의
 * 콘솔 칸, 입력은 받지 않는다).
 */
export default function VmConsole({
  vm,
  preview = false,
  remote = null,
}: {
  vm: Vm;
  preview?: boolean;
  /** 원격 범위의 원격 이름(`useApiScope()`) */
  remote?: string | null;
}) {
  const { t } = useTranslation();
  const screen = useRef<HTMLDivElement>(null);
  const rfb = useRef<RFB | null>(null);
  const [state, setState] = useState<State>("connecting");
  const [attempt, setAttempt] = useState(0);
  // 옮기는 중에도 원본 QEMU가 돈다. 확정하면 원본이 꺼져 끊기고, 다시 연결하면 대상에 붙는다.
  const running = vm.status.phase === "running" || vm.status.phase === "migrating";

  useEffect(() => {
    if (!running || !screen.current) {
      return;
    }
    setState("connecting");
    const client = new RFB(screen.current, consoleUrl(vm, remote));
    client.scaleViewport = true;
    client.viewOnly = preview;
    // disconnect()의 이벤트는 나중에 온다. 다시 연결한 뒤 앞 연결의 이벤트는 무시한다.
    const set = (next: State) => () => {
      if (rfb.current === client) {
        setState(next);
      }
    };
    client.addEventListener("connect", set("connected"));
    client.addEventListener("disconnect", set("failed"));
    rfb.current = client;
    return () => {
      rfb.current = null;
      client.disconnect();
    };
    // VM id가 같으면 상태가 바뀌어도 다시 연결하지 않는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [vm.id, running, attempt, remote]);

  async function paste() {
    try {
      const chars = Array.from(await navigator.clipboard.readText());
      for (const [sym, code, down] of keyEvents(chars.slice(0, PASTE_LIMIT).join(""))) {
        rfb.current?.sendKey(sym, code, down);
      }
      if (chars.length > PASTE_LIMIT) {
        toast.warning(t("console.pasteTruncated", { count: PASTE_LIMIT }));
      }
      rfb.current?.focus();
    } catch {
      toast.error(t("console.pasteDenied"));
    }
  }

  if (!running) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("errors.vm_not_running")}
      </p>
    );
  }
  if (preview) {
    return (
      <div className="flex flex-col gap-1">
        <div
          ref={screen}
          role="img"
          aria-label={t("console.preview", { name: vm.name })}
          data-testid="console-screen"
          className="aspect-video w-full overflow-hidden rounded-md bg-black"
        />
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <span role="status">{t(`console.${state}`)}</span>
          {state === "failed" && (
            <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
              {t("console.reconnect")}
            </Button>
          )}
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span role="status" className="mr-2 text-muted-foreground">
          {t(`console.${state}`)}
        </span>
        {state === "failed" && (
          <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
            {t("console.reconnect")}
          </Button>
        )}
        <Button
          size="sm"
          variant="outline"
          disabled={state !== "connected"}
          onClick={() => rfb.current?.sendCtrlAltDel()}
        >
          Ctrl+Alt+Del
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={state !== "connected"}
          onClick={() => void paste()}
        >
          {t("console.paste")}
        </Button>
        {document.fullscreenEnabled && (
          <Button
            size="sm"
            variant="outline"
            onClick={() => void screen.current?.requestFullscreen().catch(() => {})}
          >
            {t("console.fullscreen")}
          </Button>
        )}
        <span className="text-xs text-muted-foreground">{t("console.hint")}</span>
      </div>
      <div
        ref={screen}
        role="region"
        aria-label={t("console.screen")}
        data-testid="console-screen"
        className="aspect-[4/3] max-h-[80vh] w-full overflow-hidden rounded-md bg-black"
      />
    </div>
  );
}
