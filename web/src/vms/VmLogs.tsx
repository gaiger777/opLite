import { useQuery } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";

export type VmLogKind = components["schemas"]["VmLogKind"];
export type VmLogResponse = components["schemas"]["VmLogResponse"];

/** 고르기 차례: QEMU 이번·지난, 직렬 콘솔 이번·지난 */
export const VM_LOG_KINDS: readonly VmLogKind[] = [
  "qemu",
  "qemu_previous",
  "serial",
  "serial_previous",
];

/** 따라 보기 간격(설계 §2 — 2초) */
export const FOLLOW_MS = 2000;

const SERIAL: readonly VmLogKind[] = ["serial", "serial_previous"];

/** 터미널 제어 글자(GRUB·부팅 화면의 ANSI·VT100 이스케이프, OSC 제목, `\r`)를 걷어 화면에 보일 글만 남긴다. */
const CONTROL =
  // eslint-disable-next-line no-control-regex
  /\x1b\[[0-9;?=<>]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]|\r/g;
export function visibleText(text: string): string {
  return text.replace(CONTROL, "");
}

/**
 * VM 로그 탭(계획 138-2): QEMU 오류 출력과 직렬 콘솔 기록의 끝(서버가 64 KiB까지 주고 비밀 같은 값은 가린다). 새로 읽기,
 * 도는 VM의 따라 보기(2초), 받은 글 그대로 .txt 내려받기.
 */
export function VmLogs({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const client = useApi();
  const [kind, setKind] = useState<VmLogKind>("qemu");
  const [follow, setFollow] = useState(false);
  const running = vm.status.phase === "running";
  const following = follow && running && (kind === "qemu" || kind === "serial");
  const query = useQuery({
    queryKey: ["vm-logs", vm.id, kind],
    queryFn: () =>
      call<VmLogResponse>(
        client.GET("/vms/{key}/logs", { params: { path: { key: vm.id }, query: { kind } } }),
      ),
    refetchInterval: following ? FOLLOW_MS : false,
  });
  const body = useRef<HTMLPreElement>(null);
  const text = query.data?.text ?? "";
  // 따라 보는 동안은 새 글이 보이게 맨 아래로 내린다.
  useEffect(() => {
    if (following && body.current) {
      body.current.scrollTop = body.current.scrollHeight;
    }
  }, [following, text]);
  const labelId = useId();

  const download = () => {
    const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${vm.name}-${kind}.txt`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const data = query.data;
  let empty: string | null = null;
  if (data && SERIAL.includes(kind) && !data.serial_port) {
    empty = t("vms.logs.noSerial");
  } else if (data && !data.exists) {
    empty = t("vms.logs.none");
  } else if (data && !data.text) {
    empty = t("vms.logs.empty");
  }

  return (
    <div className="flex flex-col gap-3 pt-2">
      <div className="flex flex-wrap items-center gap-2">
        <span id={labelId} className="sr-only">
          {t("vms.logs.kind")}
        </span>
        <div role="group" aria-labelledby={labelId} className="flex flex-wrap gap-1">
          {VM_LOG_KINDS.map((k) => (
            <Button
              key={k}
              size="sm"
              variant={k === kind ? "default" : "outline"}
              aria-pressed={k === kind}
              className="whitespace-nowrap"
              onClick={() => setKind(k)}
            >
              {t(`vms.logs.kinds.${k}`)}
            </Button>
          ))}
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {running && (
            <label className="flex items-center gap-1 text-sm whitespace-nowrap">
              <input
                type="checkbox"
                checked={follow}
                onChange={(e) => setFollow(e.target.checked)}
              />
              {t("vms.logs.follow")}
            </label>
          )}
          <Button
            size="sm"
            variant="outline"
            className="whitespace-nowrap"
            onClick={() => void query.refetch()}
          >
            {t("vms.logs.refresh")}
          </Button>
          <Button
            size="sm"
            variant="outline"
            className="whitespace-nowrap"
            disabled={!text}
            onClick={download}
          >
            {t("vms.logs.download")}
          </Button>
        </div>
      </div>
      {query.error && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, query.error)}
        </p>
      )}
      {data?.truncated && (
        <p className="text-xs text-muted-foreground">{t("vms.logs.truncated")}</p>
      )}
      {empty ? (
        <p className="text-sm text-muted-foreground">{empty}</p>
      ) : (
        data && (
          <pre
            ref={body}
            aria-label={t(`vms.logs.kinds.${kind}`)}
            tabIndex={0}
            className="max-h-[60vh] overflow-auto rounded-md border bg-muted/40 p-3 font-mono text-xs whitespace-pre-wrap break-all"
          >
            {visibleText(text)}
          </pre>
        )
      )}
    </div>
  );
}
