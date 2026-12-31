import { BookOpen, Check, Circle, CircleHelp, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { openManual } from "@/guide/manualEntry";
import { chapterOf } from "@/guide/path";
import { GUIDE_STEPS, type GuideStep, guideId } from "@/guide/steps";
import { Diagram } from "@/help/Diagram";
import type { DiagramId } from "@/help/diagramIds";
import { useHelpDocked } from "@/help/help";
import { HelpText } from "@/help/HelpText";
import { useRegisterGuideDiagram } from "@/help/pageTopic";
import { useGuides } from "@/lib/guides";

/**
 * 처음 할 일 한 줄: 그 종류 목록으로 저절로 체크, 안 했으면 바로 가는 링크(갈 곳이 없으면 글로만). 이 화면 자신의 만들기로
 * 가는 일(`nav` 또는 `nav/-new`)은 링크 없이 글로만 둔다 — 그 단추는 화면 머리에 하나만 있다.
 */
export function StepRow({ step, nav }: { step: GuideStep; nav: string }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const list = useList(step.kind);
  const known = list.isSuccess && perms.lists(step.kind);
  const done = known && step.done(list.data);
  const link =
    typeof step.to === "string" ? { to: step.to } : list.isSuccess ? step.to(list.data) : undefined;
  const path = link?.to.split("?")[0];
  const here = path === nav || path === `${nav}/-new`;
  const label = link?.name
    ? t(`pageGuide.steps.${step.id}Named`, { name: link.name })
    : t(`pageGuide.steps.${step.id}`);
  // 세 모양만: 다 함(✓·흐린 글·"했음" 표) · 할 일(○·파란 링크 →) · 지금 갈 곳이 없는 할 일(○·글 + 까닭)
  return (
    <li className="flex items-center gap-2" data-guide-step={step.id} data-done={done || undefined}>
      {done ? (
        <Check aria-hidden className="size-3.5 shrink-0 text-success-fg" />
      ) : (
        <Circle aria-hidden className="size-3.5 shrink-0" />
      )}
      {done ? (
        <span className="text-muted-foreground/80">
          {label}{" "}
          <span className="ml-1 rounded bg-success-soft px-1 text-[11px] text-success-fg">
            {t("pageGuide.done")}
          </span>
        </span>
      ) : here ? (
        <span>{label}</span>
      ) : link ? (
        <Link to={link.to} className="text-brand underline-offset-4 hover:underline">
          {label} <span aria-hidden>→</span>
        </Link>
      ) : (
        <span>
          {label}
          <span className="text-muted-foreground/80"> — {t(`pageGuide.steps.${step.id}Hint`)}</span>
        </span>
      )}
    </li>
  );
}

const TITLE = "mb-0.5 text-xs font-semibold text-foreground";

/** 시작 단계(실제 상태로 체크). 단계가 없는 화면은 비어 있다. */
export function GuideSteps({ nav }: { nav: string }) {
  const { t } = useTranslation();
  const steps = GUIDE_STEPS[guideId(nav)] ?? [];
  return (
    steps.length > 0 && (
      <div>
        <h3 className={TITLE}>{t("pageGuide.first")}</h3>
        <ul className="flex flex-col gap-0.5">
          {steps.map((s) => (
            <StepRow key={s.id} step={s} nav={nav} />
          ))}
        </ul>
      </div>
    )
  );
}

/** 도움말 주제의 한 구역(없으면 비어 있다) */
export function TopicPart({
  topic,
  part,
}: {
  topic: string;
  part: "what" | "when" | "how" | "caution";
}) {
  const { t, i18n } = useTranslation();
  const key = `helpInfo.${topic}.page.${part}`;
  return (
    i18n.exists(key) && (
      <div data-guide-part={part}>
        <h3 className={part === "caution" ? "mb-0.5 text-xs font-semibold text-warning-fg" : TITLE}>
          {t(`pageGuide.part.${part}`)}
        </h3>
        <HelpText text={t(key)} />
      </div>
    )
  );
}

/** 도움말 주제의 그림(없으면 비어 있다) */
export function useTopicDiagram(topic: string): DiagramId | undefined {
  const { t, i18n } = useTranslation();
  const key = `helpInfo.${topic}.page.diagram`;
  return i18n.exists(key) ? (t(key) as DiagramId) : undefined;
}

/**
 * "이 화면" 안내(계획 116·198): 그림 · 무엇인가요 · 언제 사용하나요 · 동작 방식 · 주의 · 시작 단계(저절로 체크). 글과 그림은
 * 도움말 주제 `helpInfo.<help>.page` 그대로다. 처음엔 펼치고, 접으면 기억한다(화면 머리가 쥔다). 보기 끔 설정
 * (`data-guides="off"`)이면 숨고, 같은 도움말이 오른쪽 칸에 붙어 있으면(넓은 설정 화면) 두 벌 보이지 않게 비운다.
 */
export function PageGuide({ nav, help, onClose }: { nav: string; help: string; onClose(): void }) {
  const { t } = useTranslation();
  const { setGuides } = useGuides();
  const docked = useHelpDocked();
  const diagram = useTopicDiagram(help);
  const chapter = chapterOf(nav);
  useRegisterGuideDiagram(docked ? undefined : diagram);
  if (docked) return null;
  return (
    <section
      data-page-intro
      data-page-guide={guideId(nav)}
      aria-label={t("pageGuide.title")}
      className="@container mt-1 flex flex-col gap-3 rounded-lg border bg-muted/50 px-4 py-3 text-[13px] text-muted-foreground"
    >
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <h2 className="flex items-center gap-1.5 text-[13px] font-semibold text-foreground">
          <BookOpen aria-hidden className="size-3.5" />
          {t("pageGuide.title")}
        </h2>
        {chapter && (
          <button
            type="button"
            aria-haspopup="dialog"
            className="flex items-center gap-1 rounded text-xs text-brand underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => openManual(nav)}
          >
            <CircleHelp aria-hidden className="size-3.5" />
            {t("pageGuide.manual.place", {
              chapter: t(`pageGuide.manual.chapter.${chapter.id}.title`),
            })}
          </button>
        )}
        <span className="ml-auto flex items-center gap-3">
          <button
            type="button"
            className="text-xs underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => {
              setGuides("off");
              toast(t("pageGuide.hiddenAll"));
            }}
          >
            {t("pageGuide.hideAll")}
          </button>
          <button
            type="button"
            aria-label={t("pageGuide.hide")}
            onClick={onClose}
            className="-m-1 rounded p-1 outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X aria-hidden className="size-3.5" />
          </button>
        </span>
      </div>
      <div className="grid gap-x-8 gap-y-3 @2xl:grid-cols-2 @5xl:grid-cols-[minmax(0,400px)_minmax(0,1fr)_minmax(0,1fr)]">
        {diagram && (
          <Diagram
            id={diagram}
            className="flex items-center justify-center self-start @2xl:col-span-2 @5xl:col-span-1"
          />
        )}
        <div className="flex flex-col gap-3">
          <TopicPart topic={help} part="what" />
          <TopicPart topic={help} part="when" />
          <TopicPart topic={help} part="caution" />
        </div>
        <div className="flex flex-col gap-3">
          <TopicPart topic={help} part="how" />
          <GuideSteps nav={nav} />
        </div>
      </div>
    </section>
  );
}
