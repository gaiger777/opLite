import { Check, Circle, CircleHelp, Eye } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type HelpPart, lessonParts, pageAccess } from "@/guide/access";
import { openManual } from "@/guide/manualEntry";
import { chapterOf } from "@/guide/path";
import { GUIDE_STEPS, type GuideStep, guideId } from "@/guide/steps";
import { Zoomable } from "@/components/Zoomable";
import { Diagram } from "@/help/Diagram";
import { DIAGRAM_IDS, type DiagramId } from "@/help/diagramIds";
import { HelpText } from "@/help/HelpText";
import { GROUPS } from "@/layout/nav";
import "@/permissions/strings";

const HEADING = "text-sm font-medium text-foreground";

/**
 * 처음 할 일 한 줄: 그 종류 목록으로 저절로 체크, 안 했으면 바로 가는 링크(갈 곳이 없으면 글로만). 이 화면 자신의 만들기로
 * 가는 일(`nav` 또는 `nav/-new`)은 링크 없이 글로만 둔다 — 그 단추는 화면 머리에 하나만 있다. 권한이 없는 일은 관리자가 할 일로 보인다.
 */
function StepRow({ step, nav }: { step: GuideStep; nav: string }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const list = useList(step.kind);
  const known = list.isSuccess && perms.lists(step.kind);
  const done = known && step.done(list.data);
  const allowed = !step.needs || perms.anywhere(step.needs);
  const link =
    typeof step.to === "string" ? { to: step.to } : list.isSuccess ? step.to(list.data) : undefined;
  const path = link?.to.split("?")[0];
  const here = path === nav || path === `${nav}/-new`;
  const label = link?.name
    ? t(`pageGuide.steps.${step.id}Named`, { name: link.name })
    : t(`pageGuide.steps.${step.id}`);
  const plain = (why: string) => (
    <span>
      {label}
      <span className="text-muted-foreground/80"> — {why}</span>
    </span>
  );
  // 다 함(✓·흐린 글·"완료") · 할 일(○·파란 링크 →) · 지금 할 수 없는 일(○·글 + 까닭)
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
      ) : !allowed ? (
        plain(t("pageGuide.access.byAdmin"))
      ) : here ? (
        <span>{label}</span>
      ) : link ? (
        <Link to={link.to} className="text-brand underline-offset-4 hover:underline">
          {label} <span aria-hidden>→</span>
        </Link>
      ) : (
        plain(t(`pageGuide.steps.${step.id}Hint`))
      )}
    </li>
  );
}

/** 시작 단계(실제 상태로 체크). 단계가 없는 화면은 비어 있다. */
function GuideSteps({ nav }: { nav: string }) {
  const { t } = useTranslation();
  const steps = GUIDE_STEPS[guideId(nav)] ?? [];
  return (
    steps.length > 0 && (
      <section className="flex flex-col gap-1">
        <h3 className={HEADING}>{t("pageGuide.first")}</h3>
        <ul className="flex flex-col gap-1">
          {steps.map((s) => (
            <StepRow key={s.id} step={s} nav={nav} />
          ))}
        </ul>
      </section>
    )
  );
}

/** 도움말 주제(`vms.page`, `pools.kind`)의 한 구역. 그 글이 없으면 비어 있다. */
export function TopicPart({ topic, part }: { topic: string; part: HelpPart }) {
  const { t, i18n } = useTranslation();
  const key = `helpInfo.${topic}.${part}`;
  return (
    i18n.exists(key) && (
      <section data-help-part={part} className="flex flex-col gap-1">
        <h3 className={part === "caution" ? "text-sm font-medium text-warning-fg" : HEADING}>
          {t(`helpInfo.panel.${part}`)}
        </h3>
        <HelpText text={t(key)} />
      </section>
    )
  );
}

/** 도움말 주제의 그림. 없으면 비어 있다. */
export function TopicDiagram({ topic }: { topic: string }) {
  const { t, i18n } = useTranslation();
  const key = `helpInfo.${topic}.diagram`;
  const id = i18n.exists(key) ? (t(key) as DiagramId) : undefined;
  // 그림의 설명은 "<이름>: <설명>"이다.
  const [name = "", ...rest] = t(`helpInfo.diagram.${id}.alt`).split(": ");
  return (
    id &&
    DIAGRAM_IDS.includes(id) && (
      <figure className="flex flex-col items-center rounded-lg border bg-surface-1 p-3">
        <Zoomable
          title={name}
          description={rest.join(": ")}
          className="w-full max-w-[460px]"
          large={<Diagram id={id} className="w-full max-w-[460px]" />}
        >
          <Diagram id={id} />
        </Zoomable>
      </figure>
    )
  );
}

/**
 * 이 화면에서 내 권한으로 할 수 있는 작업과 할 수 없는 작업. 모두 할 수 있거나 누구나 조회만 하는 화면에는 없다.
 */
function AccessNote({ can, cannot }: { can: readonly Privilege[]; cannot: readonly Privilege[] }) {
  const { t } = useTranslation();
  if (cannot.length === 0) {
    return null;
  }
  const names = (list: readonly Privilege[]) =>
    list.map((p) => t(`roleInfo.privilege.${p}.name`)).join(" · ");
  return (
    <section
      data-help-access
      className="flex flex-col gap-2 rounded-lg border bg-muted/50 px-3 py-2.5 break-keep"
    >
      <h3 className={`flex items-center gap-1.5 ${HEADING}`}>
        <Eye aria-hidden className="size-4" />
        {t(can.length ? "pageGuide.access.title" : "pageGuide.access.readOnly")}
      </h3>
      {can.length > 0 && (
        <p>
          <span className="text-foreground">{t("pageGuide.access.can")}</span>: {names(can)}
        </p>
      )}
      <p>
        <span className="text-foreground">{t("pageGuide.access.cannot")}</span>: {names(cannot)}
      </p>
      <p>{t("pageGuide.access.ask")}</p>
    </section>
  );
}

/**
 * 화면 하나의 설명(계획 116·198, 사용자 2026-12-31): 그림 · 설명 · 시작 단계. 제목 옆 ⓘ가 여는 오른쪽 패널과 도움말(웹 매뉴얼)이
 * 같은 것을 보인다. 이 화면에서 바꿀 수 있는 것이 없는 사용자에게는 만드는 법과 주의 대신 확인할 것을 보인다.
 */
export function PageLesson({ help, nav }: { help: string; nav: string | undefined }) {
  const access = pageAccess(help, usePermissions());
  const topic = `${help}.page`;
  return (
    <>
      <TopicDiagram topic={topic} />
      <AccessNote {...access} />
      {lessonParts(access.readOnly).map((part) => (
        <TopicPart key={part} topic={topic} part={part} />
      ))}
      {nav !== undefined && !access.readOnly && <GuideSteps nav={nav} />}
    </>
  );
}

const PAGES = GROUPS.flatMap((g) => g.items.flatMap((i) => i.pages));

/** ⓘ 패널의 화면 설명: 같은 설명과, 도움말의 이 화면이 든 장으로 가는 단추 */
export function PageHelp({ help }: { help: string }) {
  const { t } = useTranslation();
  const nav = PAGES.find((p) => p.help === help)?.to;
  const chapter = nav === undefined ? undefined : chapterOf(nav);
  return (
    <>
      <PageLesson help={help} nav={nav} />
      {nav !== undefined && chapter && (
        <button
          type="button"
          aria-haspopup="dialog"
          className="flex items-center gap-1.5 self-start rounded text-sm text-brand underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          onClick={() => openManual(nav)}
        >
          <CircleHelp aria-hidden className="size-4" />
          {t("pageGuide.manual.place", {
            chapter: t(`pageGuide.manual.chapter.${chapter.id}.title`),
          })}
        </button>
      )}
    </>
  );
}
