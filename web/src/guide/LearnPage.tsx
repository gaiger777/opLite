import { cn } from "cn";
import { Check, Circle } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import type { WatchKind } from "@/api/types";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { GuideSteps, TopicPart, useTopicDiagram } from "@/guide/PageGuide";
import { CHAPTERS, unitId } from "@/guide/path";
import { GUIDE_STEPS } from "@/guide/steps";
import { Diagram } from "@/help/Diagram";
import { navOf, pageTitleKey, pageVisible } from "@/layout/nav";
import { readUserPref, writeUserPref } from "@/lib/prefs";

const READ_KEY = "learn.read";
/** 메뉴 이름만으로는 무엇인지 알 수 없는 화면("개요")은 그 항목의 이름으로 */
const TITLE_KEYS: Record<string, string> = { "/fleet": "nav.menu.fleet" };
const UNIT_IDS = new Set(CHAPTERS.flatMap((c) => c.units.map(unitId)));

/** 읽었다고 표시한 단원(사용자 설정에 id만 — 아는 id만 읽는다) */
function useRead() {
  const user = useOptionalPrincipal()?.user ?? "";
  const [read, setRead] = useState(
    () => new Set((readUserPref(user, READ_KEY) ?? "").split(",").filter((id) => UNIT_IDS.has(id))),
  );
  const mark = (id: string, on: boolean) => {
    const next = new Set(read);
    if (on) next.add(id);
    else next.delete(id);
    setRead(next);
    writeUserPref(user, READ_KEY, [...next].join(","));
  };
  return { read, mark };
}

/** 시작 단계를 모두 마친 화면(실제로 만든 것으로 판정) */
function useStepsDone(): (id: string) => boolean {
  const perms = usePermissions();
  const lists = {
    "storage-pool": useList("storage-pool"),
    network: useList("network"),
    volume: useList("volume"),
    vm: useList("vm"),
    "security-group": useList("security-group"),
    "backup-job": useList("backup-job"),
    backup: useList("backup"),
    "ha-group": useList("ha-group"),
    "placement-rule": useList("placement-rule"),
  } satisfies Partial<Record<WatchKind, unknown>>;
  return (id) => {
    const steps = GUIDE_STEPS[id] ?? [];
    return (
      steps.length > 0 &&
      steps.every((s) => {
        const list = lists[s.kind as keyof typeof lists];
        return list?.isSuccess && perms.lists(s.kind) && s.done(list.data as never);
      })
    );
  };
}

interface Unit {
  id: string;
  to: string;
  topic: string;
  title: string;
}

/**
 * 학습 경로(계획 198): 메뉴 화면의 그림과 설명을 배우는 차례로. 왼쪽은 장과 단원, 오른쪽은 고른 단원(`?unit=`)이다. 만든 것이 있는
 * 단원은 저절로 완료되고, 만들 것이 없는 단원은 읽음으로 표시한다. 볼 권한이 없는 화면의 단원은 보이지 않는다.
 */
export function LearnPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [params] = useSearchParams();
  const { read, mark } = useRead();
  const stepsDone = useStepsDone();
  const chapters = CHAPTERS.map((c) => ({
    id: c.id,
    units: c.units.flatMap((to): Unit[] => {
      const hit = navOf(to);
      return hit?.page && pageVisible(hit.page, perms)
        ? [
            {
              id: unitId(to),
              to,
              topic: hit.page.help,
              title: t(TITLE_KEYS[to] ?? pageTitleKey(hit)),
            },
          ]
        : [];
    }),
  })).filter((c) => c.units.length > 0);
  const all = chapters.flatMap((c) => c.units);
  const isDone = (id: string) => read.has(id) || stepsDone(id);
  const done = all.filter((u) => isDone(u.id)).length;
  const at = Math.max(
    0,
    params.has("unit")
      ? all.findIndex((u) => u.id === params.get("unit"))
      : all.findIndex((u) => !isDone(u.id)),
  );
  const unit = all[at];
  const next = all[at + 1];
  return (
    <div className="flex flex-col gap-4">
      <PageHeader nav="/learn" guide={false} description={t("pageGuide.learn.intro")} />
      <div className="flex items-center gap-3 text-sm">
        <div
          role="progressbar"
          aria-label={t("pageGuide.learn.progressLabel")}
          aria-valuemin={0}
          aria-valuemax={all.length}
          aria-valuenow={done}
          className="h-2 w-48 overflow-hidden rounded-full bg-info-soft"
        >
          <div className="h-full bg-brand" style={{ width: `${(done / all.length) * 100}%` }} />
        </div>
        <span className="text-muted-foreground">
          {t("pageGuide.learn.progress", { done, total: all.length })}
        </span>
      </div>
      <div className="grid items-start gap-6 lg:grid-cols-[260px_minmax(0,1fr)]">
        <nav
          aria-label={t("pageGuide.learn.contents")}
          className="order-2 flex flex-col gap-4 lg:order-none"
        >
          {chapters.map((c, i) => (
            <details key={c.id} open={c.units.includes(unit!)}>
              <summary className="mb-1 flex cursor-pointer justify-between gap-2 text-sm font-semibold">
                <span>
                  {i + 1}. {t(`pageGuide.learn.chapter.${c.id}.title`)}
                </span>
                <span className="font-normal text-muted-foreground tabular-nums">
                  {c.units.filter((u) => isDone(u.id)).length}/{c.units.length}
                </span>
              </summary>
              <ul>
                {c.units.map((u) => (
                  <li key={u.id}>
                    <Link
                      to={`?unit=${u.id}`}
                      aria-current={u === unit ? "true" : undefined}
                      className={cn(
                        "flex items-center gap-2 rounded px-2 py-1 text-[13px] hover:bg-muted",
                        "aria-[current=true]:bg-info-soft aria-[current=true]:font-medium",
                      )}
                    >
                      {isDone(u.id) ? (
                        <Check
                          role="img"
                          aria-label={t("pageGuide.done")}
                          className="size-3.5 shrink-0 text-success-fg"
                        />
                      ) : (
                        <Circle aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                      )}{" "}
                      {u.title}
                    </Link>
                  </li>
                ))}
              </ul>
            </details>
          ))}
        </nav>
        {unit && (
          <Lesson
            key={unit.id}
            unit={unit}
            goal={t(
              `pageGuide.learn.chapter.${chapters.find((c) => c.units.includes(unit))!.id}.goal`,
            )}
            read={read.has(unit.id)}
            made={stepsDone(unit.id)}
            next={next}
            onRead={(on) => mark(unit.id, on)}
          />
        )}
      </div>
    </div>
  );
}

function Lesson({
  unit,
  goal,
  read,
  made,
  next,
  onRead,
}: {
  unit: Unit;
  goal: string;
  read: boolean;
  made: boolean;
  next: Unit | undefined;
  onRead(on: boolean): void;
}) {
  const { t } = useTranslation();
  const diagram = useTopicDiagram(unit.topic);
  return (
    <article
      aria-labelledby="lesson-title"
      className="flex flex-col gap-5 rounded-lg border bg-card p-5 text-sm text-muted-foreground"
    >
      <header className="flex flex-col gap-1">
        <h2 id="lesson-title" className="text-lg font-semibold text-foreground">
          {unit.title}
        </h2>
        <p>{goal}</p>
      </header>
      {diagram && <Diagram id={diagram} className="flex justify-center rounded-md border p-4" />}
      <TopicPart topic={unit.topic} part="what" />
      <TopicPart topic={unit.topic} part="when" />
      <TopicPart topic={unit.topic} part="how" />
      <TopicPart topic={unit.topic} part="caution" />
      <GuideSteps nav={unit.to} />
      <footer className="flex flex-wrap items-center gap-2 border-t pt-4">
        <Button asChild>
          <Link to={unit.to}>{t("pageGuide.learn.open")}</Link>
        </Button>
        {!made && (
          <Button variant="outline" aria-pressed={read} onClick={() => onRead(!read)}>
            {t(read ? "pageGuide.learn.unread" : "pageGuide.learn.read")}
          </Button>
        )}
        {next && (
          <Button asChild variant="ghost" className="ml-auto">
            <Link to={`?unit=${next.id}`} onClick={() => !made && onRead(true)}>
              {t("pageGuide.learn.next", { name: next.title })}
            </Link>
          </Button>
        )}
      </footer>
    </article>
  );
}
