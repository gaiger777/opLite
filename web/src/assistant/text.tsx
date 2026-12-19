/* eslint-disable no-control-regex -- 보이지 않는 문자를 빼는 식이다 */
// 모델의 글 그리기(계획 84 §5.6·§8.3). 모델의 출력은 믿지 않는 글이다: **글자로만** 그린다 — HTML·마크다운 링크·이미지를
// 만들지 않고 주소를 링크로 바꾸지 않는다(React가 글을 이스케이프하고, 여기서는 어떤 태그도 글에서 만들지 않는다). 링크는
// 인용 표시 `[e3]`가 서버가 준 근거와 맞고 그 `href`가 같은 출처 경로일 때의 칩뿐이다.
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { AiEvidence } from "@/assistant/api";
import { safeHref } from "@/assistant/href";
import i18n from "@/i18n";

/**
 * 보이지 않거나 글의 방향을 뒤집는 문자를 뺀다(줄바꿈·탭은 둔다): 제어 문자, 방향 뒤집기(U+202A–202E·U+2066–2069)·방향 표시,
 * 폭 없는 문자, 태그 문자. 화면에 보이는 것과 다른 글(가짜 단추 문구 숨기기)을 만들지 못하게 한다.
 */
export function cleanText(text: string): string {
  return text.replace(INVISIBLE, "");
}

const INVISIBLE =
  /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]|\udb40[\udc00-\udc7f]/g;

// `[e3]` 또는 묶음 `[e1, e2]`
const CITATION = /\[(e\d{1,6}(?:,[ \t]*e\d{1,6}){0,9})\]/g;

/** 답은 평문으로 그리므로, 모델이 말을 어기고 쓴 마크다운 표시(굵게 `**`·머리 `#`·백틱)는 지운다. */
function dropMarks(text: string): string {
  return text.replace(/^([ \t]*)#{1,6}[ \t]+/gm, "$1").replace(/\*\*|`/g, "");
}

/**
 * 근거의 이름을 이 화면의 언어로: 아는 `code`면 번역(값은 `params` — 객체 종류·정렬은 낱말로), 모르는 `code`·옛 서버(`code`
 * 없음)·값이 모자라면 서버의 영어 이름(`label`) 그대로.
 */
export function evidenceLabel(t: TFunction, evidence: AiEvidence): string {
  const label = cleanText(evidence.label);
  const code = evidence.code ?? "";
  const key = `assistant.evidence.label.${code}`;
  if (!/^[a-z0-9_]+$/.test(code) || !i18n.exists(key)) {
    return label;
  }
  const values: Record<string, string> = {};
  for (const [name, value] of Object.entries(evidence.params ?? {})) {
    values[name] = cleanText(value);
  }
  const word = (group: string, value: string | undefined) =>
    value === undefined
      ? undefined
      : t(`assistant.evidence.${group}.${value.toLowerCase().replaceAll("_", "")}`, {
          defaultValue: value,
        });
  values.kind = word("kind", values.kind) ?? "";
  values.sort = word("sort", values.sort) ?? "";
  // 글에 넣을 값이 모자라면(옛 서버·잘린 params) 영어 이름이 낫다.
  const template = String(i18n.getResource("en", "translation", key) ?? "");
  const wanted = [...template.matchAll(/\{\{(\w+)\}\}/g)].map((m) => m[1]!);
  if (wanted.some((name) => !values[name])) {
    return label;
  }
  return t(key, values);
}

/** 인용 칩: 서버가 지은 근거 화면으로 간다 */
export function EvidenceChip({
  evidence,
  onNavigate,
}: {
  evidence: AiEvidence;
  onNavigate?(): void;
}) {
  const { t } = useTranslation();
  const href = safeHref(evidence.href);
  const label = evidenceLabel(t, evidence);
  const chip =
    "mx-0.5 inline-flex h-5 items-center rounded-full border bg-muted px-1.5 align-baseline font-mono text-[11px] leading-none text-foreground";
  if (!href) {
    return (
      <span className={chip} title={label}>
        {evidence.id}
      </span>
    );
  }
  return (
    <Link
      to={href}
      onClick={onNavigate}
      title={label}
      aria-label={t("assistant.evidence.chip", { id: evidence.id, label })}
      className={`${chip} underline-offset-2 outline-none hover:bg-accent hover:underline focus-visible:ring-2 focus-visible:ring-ring`}
    >
      {evidence.id}
    </Link>
  );
}

/**
 * 답 글. 줄바꿈은 그대로 두고(`pre-wrap`), `[e3]`·`[e1, e2]`가 아는 근거면 칩으로, 모르는 것이면 글자 그대로 둔다. 그 밖의 어떤
 * 글도(`<img>`·`[글](주소)`·`javascript:`·`https://…`) 글자다.
 */
export function AnswerText({
  text,
  evidence,
  onNavigate,
}: {
  text: string;
  evidence: ReadonlyMap<string, AiEvidence>;
  onNavigate?(): void;
}) {
  const clean = dropMarks(cleanText(text));
  const parts: React.ReactNode[] = [];
  let at = 0;
  for (const match of clean.matchAll(CITATION)) {
    const found = match[1]!.split(/,[ \t]*/).map((id) => evidence.get(id));
    // 하나라도 모르는 근거면 묶음 전체를 글자로 둔다
    if (found.some((e) => !e)) {
      continue;
    }
    parts.push(clean.slice(at, match.index));
    for (const e of found) {
      parts.push(
        <EvidenceChip key={`${match.index}-${e!.id}`} evidence={e!} onNavigate={onNavigate} />,
      );
    }
    at = match.index + match[0].length;
  }
  parts.push(clean.slice(at));
  return (
    <div data-answer className="text-[13.5px] leading-relaxed break-words whitespace-pre-wrap">
      {parts}
    </div>
  );
}
