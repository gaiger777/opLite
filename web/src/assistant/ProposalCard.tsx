// 계획 카드(계획 84 §6·§8.3). 카드는 **서버의 미리 보기**(dry run 응답)와 서버가 정한 종류·대상·동작·경고만 그린다 — 모델이 쓴
// 글은 한 글자도 들어가지 않는다. 승인은 확인 대화상자에서 한 번 더 묻고, 사람이 본 카드의 지문(`preview_hash`)을 보낸다:
// 그사이 바뀌었으면(409 `proposal_stale`) 새 카드로 바꾸고 다시 확인을 받는다.
import type { TFunction } from "i18next";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { api, ApiError, call } from "@/api/client";
import type { AiProposal } from "@/assistant/api";
import { explainError } from "@/assistant/errors";
import { cleanText } from "@/assistant/text";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { CATALOG, draftHref } from "@/composer/catalog";
import { AI_CREATE_DRAFT, assistantDraftKind, putDraft } from "@/composer/draft";
import { useOpener } from "@/components/RowActions";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import type { PlanView } from "@/declarative/api";
import i18n from "@/i18n";
import { useClusterFeature } from "@/flows/feature";
import { codeMessage } from "@/i18n/errors";
import { PlanTable } from "@/declarative/PlanTable";
import { setAssistantOpen } from "@/layout/assistantEntry";
import { formatTime } from "@/lib/format";
import { useNow } from "@/lib/useNow";

type Json = Record<string, unknown>;

const isObject = (v: unknown): v is Json =>
  typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string => (typeof v === "string" ? cleanText(v) : "");
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const strings = (v: unknown): string[] => list(v).map(str).filter(Boolean);

/**
 * 서버가 쓴 경고·덧말 하나(`{code, params, message}`)를 이 화면의 언어로: 아는 `code`면 번역(값은 `params`), 모르는 `code`면
 * 서버의 영어 문구 그대로.
 */
export function warningText(t: TFunction, w: unknown): string {
  if (!isObject(w)) {
    return str(w);
  }
  const message = str(w.message);
  const code = str(w.code);
  return codedText(t, `assistant.warning.${code}`, code, w.params, message);
}

/**
 * 서버 code의 글(`key`)에 `params`를 넣는다. 모르는 code이거나 글에 넣을 값이 모자라면(옛 서버) 서버의 영어 문구 그대로다.
 */
function codedText(
  t: TFunction,
  key: string,
  code: string,
  params: unknown,
  message: string,
): string {
  if (!/^[a-z0-9_]+$/.test(code) || !i18n.exists(key)) {
    return message;
  }
  const values: Record<string, string> = {};
  for (const [name, value] of Object.entries(isObject(params) ? params : {})) {
    values[name] = str(value);
  }
  // 넣을 값의 이름은 두 언어가 같다 — 늘 받아 둔 영어 글에서 읽는다(화면 언어가 `ko-KR`처럼 지역을 달아도)
  const template = String(i18n.getResource("en", "translation", key) ?? "");
  const wanted = [...template.matchAll(/\{\{(\w+)\}\}/g)].map((m) => m[1]!);
  if (wanted.some((name) => name !== "message" && !values[name])) {
    return message;
  }
  // 열거값인 값은 낱말로 바꾼다(모르는 값은 그대로)
  if (values.effect) {
    values.effect = t(`assistant.warningEffect.${values.effect}`, { defaultValue: values.effect });
  }
  if (values.power) {
    values.power = t(`assistant.power.${values.power}`, { defaultValue: values.power });
  }
  return t(key, { ...values, message });
}

/** 비우기가 VM을 옮기지 못하는 까닭(시뮬레이션 `blocked`의 `{reason, code, params}` — 계획 84-9) */
export function drainBlockedText(t: TFunction, b: Json): string {
  const code = str(b.code);
  return codedText(t, `assistant.drainBlocked.${code}`, code, b.params, str(b.reason));
}

const warningTexts = (t: TFunction, v: unknown): string[] =>
  list(v)
    .map((w) => warningText(t, w))
    .filter(Boolean);

/** 사람이 볼 상태: 만료 시각이 지난 대기·바뀜은 만료다(서버는 읽을 때 판정한다) */
export type CardState = AiProposal["state"];

export function cardState(p: AiProposal, now: number): CardState {
  return (p.state === "pending" || p.state === "stale") && p.expires <= now ? "expired" : p.state;
}

const TONE: Record<CardState, StatusTone> = {
  pending: "info",
  stale: "warning",
  applied: "success",
  failed: "danger",
  rejected: "neutral",
  expired: "neutral",
};

/** 제안이 하려는 일 한 줄 — 서버가 정한 종류·대상·동작에서 */
export function useCardTitle(): (p: AiProposal) => string {
  const { t } = useTranslation();
  return (p) => {
    const target = str(p.target);
    switch (p.kind) {
      case "apply":
        return t("assistant.card.title.apply");
      case "history_restore": {
        const body = isObject(p.request.body) ? p.request.body : {};
        return t("assistant.card.title.history_restore", {
          target,
          revision: String(body.revision ?? "?"),
        });
      }
      case "vm_action": {
        const action = str(p.action);
        return t(`assistant.card.title.vm.${action}`, {
          target,
          defaultValue: t("assistant.card.title.vm.other", { target, action }),
        });
      }
      case "node_drain":
        return t("assistant.card.title.node_drain", { target });
      case "create_draft":
        return t("assistant.card.title.create_draft", {
          resource: resourceLabel(t, p),
          name: target,
        });
      default:
        return str(p.kind);
    }
  };
}

/** 초안이 만들 종류의 이름(모르는 종류는 그대로) */
function resourceLabel(t: TFunction, p: AiProposal): string {
  const resource = str(p.resource);
  return t(`assistant.card.draft.resource.${resource}`, { defaultValue: resource });
}

/** 막힌 까닭(서버 미리 보기에서) */
export function blockedReason(p: AiProposal, t: TFunction): string {
  const preview = isObject(p.preview) ? p.preview : {};
  if (isObject(preview.error)) {
    const code = str(preview.error.code);
    return t("assistant.card.blockedBy", {
      message: codeMessage(t, code, str(preview.error.message)),
      code,
    });
  }
  const summary = isObject(preview.summary) ? preview.summary : {};
  const n = typeof summary.blocked === "number" ? summary.blocked : 0;
  return n > 0 ? t("assistant.card.blockedSteps", { count: n }) : t("assistant.card.blocked");
}

function isPlan(v: unknown): v is PlanView {
  return isObject(v) && Array.isArray(v.steps) && isObject(v.summary);
}

function Rows({ rows }: { rows: [string, React.ReactNode][] }) {
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-[13px]">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt className="text-muted-foreground">{label}</dt>
          <dd className="min-w-0 break-words">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

function Notes({ items, label }: { items: string[]; label: string }) {
  if (items.length === 0) {
    return null;
  }
  return (
    <ul aria-label={label} className="flex list-disc flex-col gap-0.5 pl-5 text-xs text-warning-fg">
      {items.map((w) => (
        <li key={w}>{w}</li>
      ))}
    </ul>
  );
}

const TABLE =
  "w-full text-left text-xs [&_td]:py-1 [&_td]:pr-3 [&_td]:align-top [&_th]:py-1 [&_th]:pr-3 [&_th]:font-medium [&_th]:text-muted-foreground";

/** 경보 규칙·HA 검사 문서가 있으면: 지금 적용하면 울릴 대상(서버 `preview.extra`) */
function Firing({ extra }: { extra: unknown[] }) {
  const { t } = useTranslation();
  // 열거값(참·거짓·모름, HA 검사의 결과)은 낱말로, 모르는 값은 그대로. 맞은 조건은 규칙의 식 언어 그대로다(규칙 화면과 같다).
  const truth = (v: unknown) =>
    str(v) && t(`assistant.card.truth.${str(v)}`, { defaultValue: str(v) });
  const outcome = (v: unknown) =>
    str(v) && t(`assistant.card.outcome.${str(v)}`, { defaultValue: str(v) });
  return (
    <>
      {extra.filter(isObject).map((e) => {
        const firing = isObject(e.firing) ? e.firing : {};
        const name = `${str(e.kind)} ${str(e.name)}`;
        const nodes = list(firing.nodes).filter(isObject);
        const subjects = list(firing.subjects).filter(isObject);
        return (
          <section key={name} className="flex flex-col gap-1">
            <h4 className="text-xs font-medium">{t("assistant.card.firing", { name })}</h4>
            {typeof e.error === "string" ? (
              <p className="text-xs text-muted-foreground">
                {t("assistant.card.firingUnknown", {
                  error: codeMessage(t, str(e.error_code), str(e.error)),
                })}
              </p>
            ) : nodes.length + subjects.length === 0 ? (
              <p className="text-xs text-muted-foreground">{t("assistant.card.firingNone")}</p>
            ) : (
              <div className="overflow-x-auto">
                <table className={TABLE}>
                  <thead>
                    <tr>
                      <th scope="col">{t("assistant.card.subject")}</th>
                      <th scope="col">{t("assistant.card.result")}</th>
                      <th scope="col">{t("assistant.card.matched")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {subjects.map((s, i) => {
                      const subject = isObject(s.subject) ? s.subject : {};
                      return (
                        <tr key={i} className="border-t">
                          <td>{`${str(subject.kind)}/${str(subject.name) || str(subject.id)}`}</td>
                          <td>{truth(s.truth)}</td>
                          <td>
                            {list(s.matched)
                              .filter(isObject)
                              .map((m) => str(m.text))
                              .join("; ") || "—"}
                          </td>
                        </tr>
                      );
                    })}
                    {nodes.map((n, i) => (
                      <tr key={`n${i}`} className="border-t">
                        <td>{`node/${str(n.node)}`}</td>
                        <td>{[truth(n.truth), outcome(n.outcome)].filter(Boolean).join(" · ")}</td>
                        <td>
                          {list(n.leaves)
                            .filter(isObject)
                            .map((m) => str(m.text))
                            .join("; ") || "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        );
      })}
    </>
  );
}

/** 노드 비우기의 시뮬레이션 표: 옮길 VM → 대상, 못 옮기는 VM과 까닭 */
function DrainTable({ preview }: { preview: Json }) {
  const { t } = useTranslation();
  const drains = list(preview.steps)
    .filter(isObject)
    .map((s) => s.drain)
    .filter(isObject);
  const readiness = isObject(preview.readiness) ? preview.readiness : null;
  return (
    <>
      {drains.map((d) => {
        const moved = list(d.moved).filter(isObject);
        const stuck = list(d.blocked).filter(isObject);
        const hidden = typeof d.hidden_vms === "number" ? d.hidden_vms : 0;
        return (
          <div key={str(d.node)} className="overflow-x-auto">
            <table
              className={TABLE}
              aria-label={t("assistant.card.drainTable", { node: str(d.node) })}
            >
              <thead>
                <tr>
                  <th scope="col">{t("assistant.card.vm")}</th>
                  <th scope="col">{t("assistant.card.movesTo")}</th>
                  <th scope="col">{t("assistant.card.cannotMove")}</th>
                </tr>
              </thead>
              <tbody>
                {moved.map((m) => (
                  <tr key={`m-${str(m.vm)}-${str(m.vm_name)}`} className="border-t">
                    <td>{str(m.vm_name)}</td>
                    <td>{str(m.to_name)}</td>
                    <td />
                  </tr>
                ))}
                {stuck.map((b) => (
                  <tr key={`b-${str(b.vm)}-${str(b.vm_name)}`} className="border-t">
                    <td>{str(b.vm_name)}</td>
                    <td>—</td>
                    <td className="text-danger-fg">{drainBlockedText(t, b)}</td>
                  </tr>
                ))}
                {moved.length + stuck.length === 0 && (
                  <tr className="border-t">
                    <td colSpan={3} className="text-muted-foreground">
                      {t("assistant.card.drainEmpty")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
            {hidden > 0 && (
              <p className="text-xs text-muted-foreground">
                {t("assistant.card.hiddenVms", { count: hidden })}
              </p>
            )}
          </div>
        );
      })}
      <Notes items={warningTexts(t, preview.warnings)} label={t("assistant.card.notes")} />
      {readiness && (
        <p className="text-xs text-muted-foreground">
          {t("assistant.card.readiness", {
            level: t(`assistant.card.level.${str(readiness.level)}`, {
              defaultValue: str(readiness.level),
            }),
          })}
        </p>
      )}
    </>
  );
}

/** 서버 미리 보기의 몸(종류마다) */
export function PreviewBody({ p }: { p: AiProposal }) {
  const { t } = useTranslation();
  const power = (v: unknown) => t(`assistant.power.${str(v)}`, { defaultValue: str(v) });
  const preview = isObject(p.preview) ? p.preview : {};
  if (isObject(preview.error)) {
    return null;
  }
  if (p.kind === "apply" || p.kind === "history_restore") {
    return (
      <>
        {isPlan(preview) && <PlanTable plan={preview} />}
        <Firing extra={list(preview.extra)} />
      </>
    );
  }
  if (p.kind === "vm_action" && (p.action === "migrate" || typeof preview.target === "string")) {
    const disks = typeof preview.disks_copied === "number" ? preview.disks_copied : 0;
    return (
      <>
        <Rows
          rows={[
            [t("assistant.card.vm"), str(preview.vm)],
            [
              t("assistant.card.move"),
              `${str(preview.source) || t("assistant.card.hiddenNode")} → ${str(preview.target) || t("assistant.card.hiddenNode")}`,
            ],
            [
              t("assistant.card.checks"),
              strings(preview.checks)
                .map((c) => t(`assistant.check.${c}`, { defaultValue: c }))
                .join(", ") || "—",
            ],
            ...(disks > 0
              ? ([[t("assistant.card.disksCopied"), String(disks)]] as [string, string][])
              : []),
          ]}
        />
        <Notes items={warningTexts(t, preview.warnings)} label={t("assistant.card.notes")} />
      </>
    );
  }
  if (p.kind === "vm_action") {
    return (
      <>
        <Rows
          rows={[
            [t("assistant.card.vm"), str(preview.vm)],
            [
              t("assistant.card.power"),
              <span key="power">
                {/* 다시 시작처럼 전원이 그대로면 "실행 → 실행" 대신 "실행 그대로" */}
                {str(preview.power) === str(preview.power_after) ? (
                  t("assistant.card.powerSame", { power: power(preview.power) })
                ) : (
                  <>
                    <b className="font-medium">{power(preview.power)}</b> →{" "}
                    <b className="font-medium">{power(preview.power_after)}</b>
                  </>
                )}
                <span className="text-muted-foreground">
                  {" "}
                  (
                  {t("assistant.card.phase", {
                    phase: t(`vms.phase.${str(preview.phase)}`, {
                      defaultValue: str(preview.phase),
                    }),
                  })}
                  )
                </span>
              </span>,
            ],
            ...(preview.force === true
              ? ([[t("assistant.card.mode"), t("assistant.card.force")]] as [string, string][])
              : []),
            [t("assistant.card.task"), <code key="task">{str(preview.task)}</code>],
          ]}
        />
        <Notes items={warningTexts(t, preview.warnings)} label={t("assistant.card.notes")} />
      </>
    );
  }
  if (p.kind === "node_drain") {
    return <DrainTable preview={preview} />;
  }
  if (p.kind === "create_draft") {
    // 작성기에 채울 값(서버가 그 만들기 요청 꼴로 검사한 몸)과, 경보 규칙·HA 검사면 지금 울릴 대상
    return (
      <>
        <section className="flex flex-col gap-1">
          <h4 className="text-xs font-medium">{t("assistant.card.draft.body")}</h4>
          <pre className="max-h-60 overflow-auto rounded-md bg-muted px-2.5 py-1.5 font-mono text-xs">
            {JSON.stringify(p.request.body ?? {}, null, 2)}
          </pre>
        </section>
        {isObject(preview.firing) && (
          <Firing
            extra={[{ kind: resourceLabel(t, p), name: str(p.target), firing: preview.firing }]}
          />
        )}
      </>
    );
  }
  return <pre className="overflow-x-auto text-xs">{JSON.stringify(preview, null, 2)}</pre>;
}

/** 남은 시간 "4:59" */
function remaining(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

export function ProposalCard({
  proposal: p,
  owner,
  onChange,
}: {
  proposal: AiProposal;
  /** 이 대화의 주인(승인·거절은 주인만) */
  owner: boolean;
  /** 승인·거절의 답이나 바뀐 미리 보기로 온 새 카드 */
  onChange(next: AiProposal): void;
}) {
  const { t, i18n } = useTranslation();
  const now = useNow(1000);
  const title = useCardTitle()(p);
  const state = cardState(p, now);
  const open = state === "pending" || state === "stale";
  const warnings = warningTexts(t, p.warnings);
  const blocked = p.blocked === true;
  const [confirming, setConfirming] = useState(false);
  // 확인 대화상자를 연 순간의 카드 지문 — 승인은 사람이 본 그 카드에 묶인다
  const [shownHash, setShownHash] = useState("");
  const [refreshed, setRefreshed] = useState(false);
  const [cli, setCli] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const opener = useOpener();
  const navigate = useNavigate();
  const draft = p.kind === "create_draft";
  // 초안을 받을 흐름(만들기 판의 종류)과 서버 기능 — 없으면 "작성기에서 열기"가 없다
  const entry = draft ? CATALOG.find((e) => e.id === p.resource) : undefined;
  const drafts = useClusterFeature(AI_CREATE_DRAFT);
  const canOpen = entry !== undefined && drafts !== "no" && drafts !== undefined;
  const result = isObject(p.result) ? p.result : {};
  const task = str(result.task);
  const command = `orbivisorctl ai approve ${str(p.id)}`;
  const query = str(p.request.query);

  async function approve() {
    try {
      const next = await call(
        api.POST("/ai/proposals/{id}/approve", {
          params: { path: { id: p.id } },
          body: { preview_hash: shownHash },
        }),
      );
      setRefreshed(false);
      onChange(next);
    } catch (err) {
      // 그사이 바뀌었다: 서버가 준 새 카드로 바꾸고, 대화상자를 닫아 새 미리 보기를 보고 다시 승인하게 한다
      if (err instanceof ApiError && err.code === "proposal_stale" && isObject(err.details)) {
        setRefreshed(true);
        onChange(err.details as unknown as AiProposal);
        return;
      }
      throw new Error(explainError(t, err), { cause: err });
    }
  }

  /** 초안을 두고 그 흐름의 작성기를 연다(서랍은 닫아 작성기가 보이게) */
  function openDraft() {
    if (!entry) {
      return;
    }
    const id = putDraft(assistantDraftKind(entry.id), p.request.body ?? {});
    setAssistantOpen(false);
    void navigate(draftHref(entry, id));
  }

  async function reject() {
    setBusy(true);
    setError(null);
    try {
      onChange(
        await call(api.POST("/ai/proposals/{id}/reject", { params: { path: { id: p.id } } })),
      );
    } catch (err) {
      setError(explainError(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <article
      data-proposal={p.id}
      data-state={state}
      aria-label={t("assistant.card.label", { title })}
      className="flex min-w-0 flex-col gap-3 rounded-lg border bg-card p-3 text-sm"
    >
      <header className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <h3 className="min-w-0 flex-1 text-sm font-semibold break-words">{title}</h3>
        <StatusChip tone={TONE[state]}>
          {t(`assistant.card.state.${draft && state === "pending" ? "draft" : state}`)}
        </StatusChip>
        {open && (
          <span
            title={formatTime(new Date(p.expires), i18n.language)}
            className="text-xs text-muted-foreground tabular-nums"
          >
            {t("assistant.card.expiresIn", { time: remaining(p.expires - now) })}
          </span>
        )}
      </header>
      {!draft && <p className="text-xs text-muted-foreground">{t("assistant.card.fromServer")}</p>}
      {(refreshed || state === "stale") && open && (
        <p
          role="status"
          className="rounded-md bg-warning-soft px-2.5 py-1.5 text-xs text-warning-fg"
        >
          {t("assistant.card.changed")}
        </p>
      )}
      <PreviewBody p={p} />
      {draft ? (
        <p className="text-xs text-muted-foreground">{t("assistant.card.draft.note")}</p>
      ) : (
        <p className="font-mono text-xs break-all text-muted-foreground">
          {t("assistant.card.applies")} {str(p.request.method)} /api/v1{str(p.request.path)}
          {query && `?${query}`}
        </p>
      )}
      {state === "applied" && (
        <p className="flex flex-wrap items-center gap-2 text-[13px]">
          {t("assistant.card.applied")}
          {task && (
            <Link
              to={`/tasks?task=${encodeURIComponent(task)}`}
              className="text-brand underline-offset-4 hover:underline"
            >
              {t("assistant.card.seeTask")}
            </Link>
          )}
        </p>
      )}
      {state === "failed" &&
        (str(result.code) === "unknown_outcome" ? (
          <p role="alert" className="text-[13px] text-danger-fg">
            {t("assistant.card.unknownOutcome")}{" "}
            <Link to="/tasks" className="underline underline-offset-4">
              {t("assistant.card.taskList")}
            </Link>
          </p>
        ) : (
          <p role="alert" className="text-[13px] break-words text-danger-fg">
            {t("assistant.card.failed", {
              message: codeMessage(t, str(result.code), str(result.message)),
              code: str(result.code),
            })}
          </p>
        ))}
      {open && warnings.length > 0 && (
        <div
          role="group"
          aria-label={t("assistant.card.warnings")}
          className="flex gap-2 rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-[13px] text-warning-fg"
        >
          <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
          <div className="flex min-w-0 flex-col gap-1">
            <span className="font-semibold">{t("assistant.card.warnings")}</span>
            <ul className="flex list-disc flex-col gap-0.5 pl-4">
              {warnings.map((w) => (
                <li key={w} className="break-words">
                  {w}
                </li>
              ))}
            </ul>
          </div>
        </div>
      )}
      {open && blocked && (
        <p role="alert" className="text-[13px] break-words text-danger-fg">
          {blockedReason(p, t)} {t("assistant.card.blockedHint")}
        </p>
      )}
      {error && (
        <p role="alert" className="text-[13px] text-destructive">
          {error}
        </p>
      )}
      {open && owner && draft && (
        <div className="flex flex-wrap items-center gap-2">
          {canOpen && (
            <Button type="button" size="sm" onClick={openDraft}>
              {t("assistant.card.draft.open")}
            </Button>
          )}
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => void reject()}
          >
            {t("assistant.card.draft.dismiss")}
          </Button>
        </div>
      )}
      {open && owner && !draft && (
        <div className="flex flex-wrap items-center gap-2">
          {/* 주 단추가 아니다 — 확인 대화상자에서 한 번 더 묻는다 */}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={blocked || busy || !p.preview_hash}
            onClick={(e) => {
              setShownHash(p.preview_hash ?? "");
              opener.from(e.currentTarget, () => setConfirming(true));
            }}
          >
            {t("assistant.card.approve")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => void reject()}
          >
            {t("assistant.card.reject")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-expanded={cli}
            onClick={() => setCli(!cli)}
          >
            {t("assistant.card.cli")}
          </Button>
        </div>
      )}
      {open && !owner && (
        <p className="text-xs text-muted-foreground">{t("assistant.card.ownerOnly")}</p>
      )}
      {open && owner && !draft && cli && (
        <div className="flex items-center gap-2 rounded-md bg-muted px-2.5 py-1.5">
          <code className="min-w-0 flex-1 font-mono text-xs break-all">{command}</code>
          <CopyButton text={command} label={t("assistant.card.copyCli")} />
        </div>
      )}
      <ConfirmDialog
        open={confirming}
        onOpenChange={setConfirming}
        title={t("assistant.card.confirmTitle")}
        description={t("assistant.card.confirmBody", { title })}
        impact={warnings}
        confirmLabel={t("assistant.card.confirm")}
        returnFocus={opener.ref}
        onConfirm={approve}
      >
        <p className="font-mono text-xs break-all text-muted-foreground">
          {str(p.request.method)} /api/v1{str(p.request.path)}
          {query && `?${query}`}
        </p>
      </ConfirmDialog>
    </article>
  );
}
