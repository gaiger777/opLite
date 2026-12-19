// 공개(계획 84 §3·§8.3): 무엇이 어디로 나가는지. 처음 쓸 때 확인 대화상자로 보이고("이해했음" — 이 브라우저에 사용자별로
// 기억), 서랍 머리의 "밖으로 나가는 자료"가 언제든 다시 연다. "보낸 자료 보기"는 이 대화에서 공급자에 실제로 보낸 요청 몸이다.
import { useQuery } from "@tanstack/react-query";
import { Fragment } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { AiDisclosure } from "@/assistant/api";
import { explainError } from "@/assistant/errors";
import { cleanText } from "@/assistant/text";
import { Button } from "@/components/ui/button";
import { staysInCluster } from "@/diagnose/AiSummary";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { readUserPref, writeUserPref } from "@/lib/prefs";

const ACK_KEY = "assistant.disclosure";

/** 공개 내용의 지문: 무엇이·어디로·어떻게가 바뀌면 다시 확인을 받는다 */
export function disclosureMark(d: AiDisclosure): string {
  const text = JSON.stringify([
    d.host,
    d.model,
    d.provider,
    d.redaction,
    d.retention_days,
    d.admin_transcripts,
    // 묶음이 보내는 자료 글이 바뀌어도 다시 묻는다(계획 138-4 보안 검토)
    d.tools.map((tool) => [tool.group, tool.sends]),
    d.notice ?? "",
    (d.mcp_servers ?? []).map((m) => [m.name, m.host, m.tools]),
  ]);
  let hash = 5381;
  for (let i = 0; i < text.length; i += 1) {
    hash = ((hash << 5) + hash + text.charCodeAt(i)) | 0;
  }
  return String(hash >>> 0);
}

export function isAcknowledged(user: string, d: AiDisclosure): boolean {
  return readUserPref(user, ACK_KEY) === disclosureMark(d);
}

export function acknowledge(user: string, d: AiDisclosure) {
  writeUserPref(user, ACK_KEY, disclosureMark(d));
}

function Block({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-1">
      <h3 className="text-[13px] font-semibold">{title}</h3>
      <div className="text-[13px] text-muted-foreground">{children}</div>
    </section>
  );
}

/** 공개 내용(대화상자의 몸) */
export function DisclosureBody({ disclosure: d }: { disclosure: AiDisclosure }) {
  const { t } = useTranslation();
  const r = d.redaction;
  const onOff = (v: boolean) =>
    t(v ? "assistant.disclosure.hidden" : "assistant.disclosure.sentAsIs");
  return (
    <div className="flex flex-col gap-4">
      <Block title={t("assistant.disclosure.where")}>
        <p>
          {t("assistant.disclosure.whereBody", { provider: t(`assistant.provider.${d.provider}`) })}
        </p>
        <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5">
          <dt>{t("assistant.disclosure.host")}</dt>
          <dd className="font-mono text-xs break-all text-foreground">{d.host}</dd>
          <dt>{t("assistant.disclosure.model")}</dt>
          <dd className="font-mono text-xs break-all text-foreground">{d.model}</dd>
        </dl>
      </Block>
      {d.mcp_servers && d.mcp_servers.length > 0 && (
        <Block title={t("assistant.disclosure.external")}>
          <p>{t("assistant.disclosure.externalBody")}</p>
          <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5">
            {d.mcp_servers.map((m) => (
              <Fragment key={m.name}>
                <dt>{m.name}</dt>
                <dd className="font-mono text-xs break-all text-foreground">
                  {m.host} — {m.tools.join(", ")}
                </dd>
              </Fragment>
            ))}
          </dl>
        </Block>
      )}
      <Block title={t("assistant.disclosure.what")}>
        <p>{t("assistant.disclosure.whatBody")}</p>
        <ul className="mt-1 flex list-disc flex-col gap-0.5 pl-5">
          {d.tools.map((tool) => (
            <li key={tool.group}>
              <span className="font-medium text-foreground">
                {t(`assistant.tools.${tool.group}.name`, { defaultValue: tool.group })}
              </span>{" "}
              — {t(`assistant.tools.${tool.group}.sends`, { defaultValue: tool.sends })}
            </li>
          ))}
        </ul>
      </Block>
      <Block title={t("assistant.disclosure.notSent")}>
        <ul className="flex list-disc flex-col gap-0.5 pl-5">
          {d.not_sent.map((item) => (
            <li key={item}>{t(`assistant.notSent.${item}`, { defaultValue: item })}</li>
          ))}
        </ul>
      </Block>
      <Block title={t("assistant.disclosure.redaction")}>
        <ul className="flex list-disc flex-col gap-0.5 pl-5">
          <li>
            {t("assistant.redaction.ip")}: {onOff(r.ip)}
          </li>
          <li>
            {t("assistant.redaction.mac")}: {onOff(r.mac)}
          </li>
          <li>
            {t("assistant.redaction.users")}: {onOff(r.users)}
          </li>
          <li>
            {t("assistant.redaction.names")}: {onOff(r.names)}
          </li>
          <li>
            {t("assistant.redaction.free_text")}: {t(`assistant.freeText.${r.free_text}`)}
          </li>
        </ul>
      </Block>
      <Block title={t("assistant.disclosure.retention")}>
        <p>{t("assistant.disclosure.retentionBody", { count: d.retention_days })}</p>
        <p>
          {t(
            d.admin_transcripts
              ? "assistant.disclosure.adminReads"
              : "assistant.disclosure.adminMetaOnly",
          )}
        </p>
      </Block>
      {d.notice && (
        <Block title={t("assistant.disclosure.notice")}>
          <p className="rounded-md border bg-muted/50 px-2.5 py-2 break-words whitespace-pre-wrap text-foreground">
            {cleanText(d.notice)}
          </p>
        </Block>
      )}
    </div>
  );
}

/** 공개 대화상자. `onAccept`가 있으면 처음 쓸 때의 확인("이해했음")이다. */
export function DisclosureDialog({
  disclosure,
  onAccept,
  onClose,
}: {
  disclosure: AiDisclosure;
  onAccept?(): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="lg" data-assistant-dialog>
        <DialogHeader>
          <DialogTitle>{t("assistant.disclosure.title")}</DialogTitle>
          <DialogDescription>
            {t(
              `assistant.disclosure.${onAccept ? "first" : "description"}${staysInCluster(disclosure) ? "Local" : ""}`,
            )}
          </DialogDescription>
        </DialogHeader>
        <DisclosureBody disclosure={disclosure} />
        {/* 내용이 길어도 단추 줄은 늘 보인다 */}
        <DialogFooter className="sticky -bottom-4 bg-muted">
          {onAccept ? (
            <>
              <Button type="button" variant="outline" onClick={onClose}>
                {t("common.cancel")}
              </Button>
              <Button type="button" onClick={onAccept}>
                {t("assistant.disclosure.accept")}
              </Button>
            </>
          ) : (
            <Button type="button" variant="outline" onClick={onClose}>
              {t("assistant.close")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** 화면에 그릴 요청 몸의 최대 글자 수(넘으면 앞쪽을 자른다 — 최근 것이 뒤에 있다) */
export const SENT_CAP = 400_000;

/** "보낸 자료 보기": 이 대화에서 공급자에 실제로 보낸 요청 몸들(가린 뒤, 키 없음). 읽기만 한다. */
export function SentDialog({ conversation, onClose }: { conversation: string; onClose(): void }) {
  const { t } = useTranslation();
  const sent = useQuery({
    queryKey: ["ai", "sent", conversation],
    queryFn: () =>
      call(api.GET("/ai/conversations/{id}/sent", { params: { path: { id: conversation } } })),
    retry: false,
    staleTime: 0,
  });
  const bodies = (sent.data?.requests ?? []).map((r) => JSON.stringify(r, null, 2));
  let budget = SENT_CAP;
  const shown: { n: number; text: string }[] = [];
  for (let i = bodies.length - 1; i >= 0 && budget > 0; i -= 1) {
    const text = bodies[i]!.slice(0, budget);
    budget -= text.length;
    shown.unshift({ n: i + 1, text });
  }
  const cut = sent.data?.truncated === true || shown.length < bodies.length || budget <= 0;
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="xl" data-assistant-dialog>
        <DialogHeader>
          <DialogTitle>{t("assistant.sent.title")}</DialogTitle>
          <DialogDescription>{t("assistant.sent.description")}</DialogDescription>
        </DialogHeader>
        {sent.isPending && <p className="text-muted-foreground">{t("common.loading")}</p>}
        {sent.error && (
          <p role="alert" className="text-destructive">
            {explainError(t, sent.error)}
          </p>
        )}
        {sent.data && bodies.length === 0 && (
          <p className="text-muted-foreground">{t("assistant.sent.none")}</p>
        )}
        {cut && sent.data && bodies.length > 0 && (
          <p role="status" className="text-xs text-warning-fg">
            {t("assistant.sent.truncated")}
          </p>
        )}
        <div className="flex min-w-0 flex-col gap-3">
          {shown.map(({ n, text }) => (
            <section key={n} className="flex min-w-0 flex-col gap-1">
              <h3 className="text-xs font-medium text-muted-foreground">
                {t("assistant.sent.request", { n, total: bodies.length })}
              </h3>
              <pre
                tabIndex={0}
                aria-label={t("assistant.sent.request", { n, total: bodies.length })}
                className="max-h-[50svh] overflow-auto rounded-md border bg-muted p-2 font-mono text-xs break-words whitespace-pre-wrap"
              >
                {text}
              </pre>
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
