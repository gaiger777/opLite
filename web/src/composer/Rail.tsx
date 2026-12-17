// 요약·만들기 줄(만들기 개편 설계 §4.1 — VM 빌더 요약에서 옮김): 흐름이 짓는 한 문장, 남은 필수 수, 검사(서버 확인 상태와
// 문제 목록 — 누르면 그 패널), 만들기 줄. 넓은 화면은 오른쪽 320px, 좁은 화면은 캔버스 아래(만들기는 아래 고정 띠).
import { type ReactNode, useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import type { Problem } from "@/composer/problems";
import type { ServerCheck } from "@/composer/useServerCheck";
import { serverErrorMessage } from "@/i18n/errors";
import { cn } from "@/lib/utils";

/** 바로 보이는 문제 수(나머지는 "n개 더" — 요약이 한 화면을 넘지 않게) */
const SHOWN = 3;

/** 문제 목록(누르면 `onPick` — 그 패널로) */
export function ProblemList({
  list,
  text,
  onPick,
}: {
  list: readonly Problem[];
  text(p: Problem): string;
  onPick(p: Problem): void;
}) {
  const { t } = useTranslation();
  const [all, setAll] = useState(false);
  const shown = all ? list : list.slice(0, SHOWN);
  return (
    <>
      {list.length > 0 && (
        <ul
          className={cn("flex flex-col", all && "max-h-48 overflow-y-auto")}
          aria-label={t("composer.check.list")}
        >
          {shown.map((p, i) => (
            <li key={i}>
              <button
                type="button"
                data-level={p.level}
                className="w-full rounded-md px-1 py-0.5 text-left text-xs break-words hover:bg-muted"
                onClick={() => onPick(p)}
              >
                <span className="font-medium">{t(`composer.check.${p.level}`)}</span>{" "}
                <Short text={text(p)} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {list.length > SHOWN && (
        <Button
          type="button"
          variant="link"
          size="sm"
          className="h-auto self-start p-0 text-xs"
          onClick={() => setAll(!all)}
        >
          {all
            ? t("composer.check.fewer")
            : t("composer.check.more", { count: list.length - SHOWN })}
        </Button>
      )}
    </>
  );
}

/** 긴 글(서버의 영어 원문 오류 등)은 두 줄까지 — 문제 단추 안이라 펼침 단추는 따로 두지 않고 title로 */
function Short({ text }: { text: string }) {
  return (
    <span className="cx-clamp" title={text}>
      {text}
    </span>
  );
}

/** 서버 확인 상태 줄(`status` 글은 흐름이 짓는다): 값이 바뀌었으면 "다시 확인", 실패면 까닭과 다시 확인 단추 */
export function ServerLine({ server, status }: { server: ServerCheck<unknown>; status: string }) {
  const { t } = useTranslation();
  return (
    <>
      <p className="text-sm" data-stale={server.stale ? "" : undefined}>
        {status}
        {server.stale && server.status !== "off" && (
          <span className="block text-xs text-muted-foreground">{t("composer.check.stale")}</span>
        )}
      </p>
      {server.status === "failed" && (
        <p className="text-xs text-muted-foreground">
          {serverErrorMessage(t, server.error, ["not_found"])}{" "}
          <Button
            type="button"
            variant="link"
            size="sm"
            className="h-auto p-0 text-xs"
            onClick={server.retry}
          >
            {t("composer.check.retry")}
          </Button>
        </p>
      )}
    </>
  );
}

/** 작성기의 요약·만들기 줄 */
export function Rail({
  sentence,
  left,
  problems,
  text,
  onProblem,
  server,
  serverProblems = 0,
  preview,
  bar,
  className,
}: {
  /** 흐름이 짓는 한 문장 */
  sentence: string;
  /** 남은 필수 패널 수 */
  left: number;
  problems: readonly Problem[];
  text(p: Problem): string;
  onProblem(p: Problem): void;
  /** 서버 확인(있는 흐름만) */
  server?: ServerCheck<unknown>;
  /** 서버 확인이 찾은 문제 수 */
  serverProblems?: number;
  /** 서버 확인 답의 미리보기(계획 120 — 흐름이 그림, 지난 답이면 흐림) */
  preview?: { node: ReactNode; stale: boolean };
  /** 만들기 줄(좁은 화면은 밖의 고정 띠 — 없음) */
  bar?: ReactNode;
  className?: string;
}) {
  const { t } = useTranslation();
  const checks = useId();
  const status =
    server?.status === "done"
      ? serverProblems
        ? t("composer.check.problems", { count: serverProblems })
        : t("composer.check.ok")
      : server && t(`composer.check.${server.status}`);
  return (
    <aside
      aria-label={t("composer.rail.label")}
      className={cn(
        "cx-rail flex min-w-0 flex-col gap-2.5 rounded-lg border bg-card p-3",
        className,
      )}
    >
      <p className="text-sm font-medium">{sentence}</p>
      <p className="text-xs text-muted-foreground">
        {left > 0 ? t("composer.rail.left", { count: left }) : t("composer.rail.ready")}
      </p>
      <section aria-labelledby={checks} className="flex flex-col gap-1">
        <h2 id={checks} className="text-xs font-medium text-muted-foreground">
          {t("composer.check.title")}
        </h2>
        {server && status && <ServerLine server={server} status={status} />}
        <ProblemList list={problems} text={text} onPick={onProblem} />
      </section>
      {preview && (
        <section
          aria-labelledby={`${checks}-preview`}
          data-stale={preview.stale ? "" : undefined}
          className={cn("flex min-w-0 flex-col gap-1.5", preview.stale && "opacity-50")}
        >
          <h2 id={`${checks}-preview`} className="text-xs font-medium text-muted-foreground">
            {t("composer.check.preview")}
          </h2>
          {preview.node}
        </section>
      )}
      {bar}
    </aside>
  );
}
