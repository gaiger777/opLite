import { BookOpen, Check, Circle, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { GUIDE_STEPS, type GuideStep, guideId } from "@/guide/steps";
import { openHelp } from "@/help/help";

/** '이 화면은'·'처음 할 일' 중 보이는 칸 수(0~2)에 따른 넓은 화면의 열 — 칸이 적으면 남은 너비를 다 쓴다 */
const COLUMNS = [
  "",
  "md:grid-cols-2",
  "md:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)_minmax(0,1.2fr)]",
];

/**
 * 처음 할 일 한 줄: 그 종류 목록으로 저절로 체크, 안 했으면 바로 가는 링크(갈 곳이 없으면 글로만). 이 화면 자신의 만들기로
 * 가는 일(`nav` 또는 `nav/-new`)은 링크 없이 글로만 둔다 — 그 단추는 화면 머리에 하나만 있다.
 */
function StepRow({ step, nav }: { step: GuideStep; nav: string }) {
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

/**
 * "이 화면" 안내(계획 116 — 설계 §6): 무엇을 하는 곳(`intro`) · 처음 할 일(저절로 체크) · 설정하면 어떻게 움직이나 + 자세한
 * 안내(도움말 `<help>.page`). 처음엔 펼치고, 접으면 기억한다(화면 머리가 쥔다). 보기 끔 설정(`data-guides="off"`)이면 숨는다.
 */
export function PageGuide({
  nav,
  intro,
  help,
  onClose,
}: {
  nav: string;
  intro?: string;
  help?: string;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = guideId(nav);
  const steps = GUIDE_STEPS[id] ?? [];
  return (
    <section
      data-page-intro
      data-page-guide={id}
      aria-label={t("pageGuide.title")}
      className="mt-1 flex items-start gap-2 rounded-md bg-muted/70 px-3 py-2 text-[13px] text-muted-foreground"
    >
      <BookOpen aria-hidden className="mt-0.5 size-3.5 shrink-0" />
      <div
        className={`grid min-w-0 flex-1 gap-x-6 gap-y-2 ${COLUMNS[Number(!!intro) + Number(steps.length > 0)]}`}
      >
        {intro && (
          <div>
            <h2 className="mb-0.5 text-xs font-medium text-foreground">{t("pageGuide.what")}</h2>
            <p>{intro}</p>
          </div>
        )}
        {steps.length > 0 && (
          <div>
            <h2 className="mb-0.5 text-xs font-medium text-foreground">{t("pageGuide.first")}</h2>
            <ul className="flex flex-col gap-0.5">
              {steps.map((s) => (
                <StepRow key={s.id} step={s} nav={nav} />
              ))}
            </ul>
          </div>
        )}
        <div>
          <h2 className="mb-0.5 text-xs font-medium text-foreground">{t("pageGuide.how")}</h2>
          <p>{t(`pageGuide.page.${id}.how`)}</p>
          {help && (
            <button
              type="button"
              aria-haspopup="dialog"
              className="mt-0.5 text-brand underline-offset-4 hover:underline"
              onClick={() => openHelp({ topic: `${help}.page`, label: t("help.aboutPage") })}
            >
              {t("pageGuide.more")}
            </button>
          )}
        </div>
      </div>
      <button
        type="button"
        aria-label={t("pageGuide.hide")}
        onClick={onClose}
        className="-m-1 rounded p-1 outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <X aria-hidden className="size-3.5" />
      </button>
    </section>
  );
}
