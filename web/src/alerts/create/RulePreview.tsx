// 경보 규칙 지금 평가(계획 120 §4): 작성기 rail의 "미리보기" 칸. 서버 `POST /alert-rules/-preview`(규칙 나무의 "지금 평가"와 같은
// 끝점 — 저장하지 않은 조건을 지금 값으로 평가)의 답을 조건을 바꿀 때마다 문장과 대상 목록으로 보인다.
import type { TFunction } from "i18next";

import { subjectText } from "@/alerts/alerts";
import type { components } from "@/api/schema";

type PreviewResponse = components["schemas"]["AlertPreviewResponse"];
type Subject = PreviewResponse["subjects"][number];

/** 처음 보일 울리는 대상 수 */
const SHOWN = 6;

const round = (v: number) => (Math.abs(v) >= 100 ? Math.round(v) : Math.round(v * 10) / 10);

function valueText(t: TFunction, s: Subject): string {
  const { value, threshold } = s.tree;
  if (value === undefined) return "";
  return threshold === undefined
    ? t("alertCreate.rule.preview.value", { value: round(value) })
    : t("alertCreate.rule.preview.valueThreshold", {
        value: round(value),
        threshold: round(threshold),
      });
}

export function AlertRulePreview({ t, preview }: { t: TFunction; preview: PreviewResponse }) {
  const firing = preview.subjects.filter((s) => s.truth === "true");
  const unknown = preview.subjects.filter((s) => s.truth === "unknown").length;
  const quiet = preview.subjects.length - firing.length - unknown;
  return (
    <div className="flex flex-col gap-1.5" data-alert-preview>
      <p className="text-sm">
        {preview.subjects.length === 0
          ? t("alertCreate.rule.preview.none")
          : firing.length === 0
            ? t("alertCreate.rule.preview.quiet", { count: preview.subjects.length })
            : t("alertCreate.rule.preview.firing", {
                count: firing.length,
                total: preview.subjects.length,
              })}
      </p>
      {firing.length > 0 && (
        <ul className="flex flex-col gap-0.5 text-xs">
          {firing.slice(0, SHOWN).map((s) => (
            <li
              key={`${s.subject.kind}/${s.subject.id}/${s.subject.port ?? ""}`}
              className="break-words"
            >
              <span className="font-mono">{subjectText(s.subject)}</span>{" "}
              <span className="text-muted-foreground">
                {[valueText(t, s), ...(s.matched ?? []).map((m) => m.text)]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </li>
          ))}
          {firing.length > SHOWN && (
            <li className="text-muted-foreground">
              {t("alertCreate.rule.preview.more", { count: firing.length - SHOWN })}
            </li>
          )}
        </ul>
      )}
      {(quiet > 0 || unknown > 0) && firing.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("alertCreate.rule.preview.rest", { quiet, unknown })}
        </p>
      )}
      {preview.notes.length > 0 && (
        <ul className="flex flex-col gap-0.5 text-xs text-muted-foreground">
          {preview.notes.map((n) => (
            <li key={n.code}>{t(`rules.previewNote.${n.code}`, { defaultValue: n.message })}</li>
          ))}
        </ul>
      )}
      {(preview.unreachable.length > 0 || preview.unsupported.length > 0) && (
        <p className="text-xs text-muted-foreground">
          {t("alertCreate.rule.preview.partial", {
            nodes: [...preview.unreachable, ...preview.unsupported].join(", "),
          })}
        </p>
      )}
    </div>
  );
}
