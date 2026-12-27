import "@xterm/xterm/css/xterm.css";

import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import type { Vm } from "@/api/types";
import { Button } from "@/components/ui/button";
import { consoleUrl } from "@/vms/consoleUrl";
import { strongContainer } from "@/vms/container";
import { keyMessages, sizeMessage } from "@/vms/terminalMessages";

type State = "connecting" | "connected" | "failed";

/** 컨테이너의 글자 콘솔. `VmConsole`과 같은 통로와 권한을 쓴다. `preview`면 보기만 하고 크기도 바꾸지 않는다. */
export default function ContainerConsole({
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
  const terminal = useRef<Terminal | null>(null);
  // 지난 출력에 든 물음(커서 자리 등)에 터미널이 스스로 답한다. 사람이 손대기 전에는 보내지 않는다.
  const touched = useRef(false);
  const [state, setState] = useState<State>("connecting");
  const [attempt, setAttempt] = useState(0);
  const running = vm.status.phase === "running";
  // 강한 격리의 콘솔은 직렬 포트라 크기를 알릴 길이 없다. 안에서는 늘 80×24로 안다.
  const fixed = strongContainer(vm);

  useEffect(() => {
    if (!running || !screen.current) {
      return;
    }
    setState("connecting");
    touched.current = false;
    const term = new Terminal({
      disableStdin: preview,
      fontSize: preview ? 9 : 14,
      fontFamily: "ui-monospace, Menlo, Consolas, monospace",
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(screen.current);
    const socket = new WebSocket(consoleUrl(vm, remote));
    socket.binaryType = "arraybuffer";
    const send = (data: Uint8Array<ArrayBuffer>) => {
      if (!preview && socket.readyState === WebSocket.OPEN) {
        socket.send(data);
      }
    };
    term.onData((data) => {
      if (touched.current) {
        keyMessages(data).forEach(send);
      }
    });
    if (!fixed) {
      term.onResize(({ cols, rows }) => send(sizeMessage(cols, rows)));
    }
    // 정리한 뒤에 오는 앞 연결의 사건은 무시한다.
    let current = true;
    const on = (event: string, next: State) =>
      socket.addEventListener(event, () => {
        if (current) {
          setState(next);
        }
      });
    on("open", "connected");
    on("close", "failed");
    socket.addEventListener("open", () => {
      if (!fixed) {
        send(sizeMessage(term.cols, term.rows));
      }
      if (!preview) {
        term.focus();
      }
    });
    socket.addEventListener("message", (e: MessageEvent<ArrayBuffer>) => {
      term.write(new Uint8Array(e.data));
    });
    const sizes = new ResizeObserver(() => !fixed && fit.fit());
    sizes.observe(screen.current);
    terminal.current = term;
    return () => {
      current = false;
      terminal.current = null;
      sizes.disconnect();
      socket.close();
      term.dispose();
    };
    // VM id가 같으면 상태가 바뀌어도 다시 연결하지 않는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [vm.id, running, attempt, remote]);

  async function paste() {
    try {
      const text = await navigator.clipboard.readText();
      touched.current = true;
      terminal.current?.paste(text);
      terminal.current?.focus();
    } catch {
      toast.error(t("console.pasteDenied"));
    }
  }

  if (!running) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("console.containerOff")}
      </p>
    );
  }
  const status = (
    <>
      <span role="status" className="mr-2 text-muted-foreground">
        {t(state === "failed" ? "console.containerFailed" : `console.${state}`)}
      </span>
      {state === "failed" && (
        <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
          {t("console.reconnect")}
        </Button>
      )}
    </>
  );
  if (preview) {
    return (
      <div className="flex flex-col gap-1">
        <div
          ref={screen}
          role="img"
          aria-label={t("console.preview", { name: vm.name })}
          className="aspect-video w-full overflow-hidden rounded-md bg-black"
        />
        <div className="flex items-center gap-2 text-xs">{status}</div>
      </div>
    );
  }
  const touch = () => {
    touched.current = true;
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        {status}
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
        <span className="text-xs text-muted-foreground">{t("console.containerHint")}</span>
        {fixed && (
          <span className="text-xs text-muted-foreground">{t("console.containerFixed")}</span>
        )}
      </div>
      <div
        ref={screen}
        role="region"
        aria-label={t("console.terminal")}
        onKeyDownCapture={touch}
        onPointerDownCapture={touch}
        onPasteCapture={touch}
        className={`h-[70vh] w-full rounded-md bg-black ${fixed ? "overflow-auto" : "overflow-hidden"}`}
      />
    </div>
  );
}
