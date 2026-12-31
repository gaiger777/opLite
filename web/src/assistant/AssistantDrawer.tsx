// AI 도우미 서랍(계획 84 §8.3): 어느 화면에서나 같은 대화가 열린다. 머리(새 대화·대화 목록·밖으로 나가는 자료), 대화 보기,
// 아래 입력 칸(도는 동안 "멈추기"). 기능이 없거나(업그레이드 중) 꺼져 있거나 설정이 덜 됐으면 그 까닭을 말로 보인다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { History, Plus, Square, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, ApiError, call } from "@/api/client";
import { type AiConversationMeta, CONVERSATIONS_KEY, DISCLOSURE_KEY } from "@/assistant/api";
import { ConversationView } from "@/assistant/Conversation";
import { acknowledge, DisclosureDialog, isAcknowledged, SentDialog } from "@/assistant/Disclosure";
import { explainError } from "@/assistant/errors";
import { cleanText } from "@/assistant/text";
import { useConversation } from "@/assistant/useConversation";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { ResizableSheetContent } from "@/components/ResizableSheet";
import { Sheet, SheetTitle } from "@/components/ui/sheet";
import { Stamp } from "@/components/Stamp";
import {
  type AssistantAsk,
  type AssistantContext,
  setAssistantOpen,
  takeAssistantAsk,
  useAssistantState,
} from "@/layout/assistantEntry";

/** 도우미를 쓸 수 없는 까닭(공개 끝점의 답에서) */
type Gate = "loading" | "ready" | "upgrade" | "disabled" | "forbidden" | "error";

function gateOf(query: { data?: unknown; error: unknown; isPending: boolean }): Gate {
  if (query.data) {
    return "ready";
  }
  if (query.isPending) {
    return "loading";
  }
  const err = query.error;
  if (err instanceof ApiError) {
    if (err.code === "cluster_upgrading") return "upgrade";
    if (err.code === "ai_disabled") return "disabled";
    if (err.status === 403) return "forbidden";
  }
  return "error";
}

function StateNote({ title, children }: { title: string; children?: React.ReactNode }) {
  return (
    <div
      role="status"
      data-assistant-state
      className="flex flex-col items-center gap-2 rounded-lg border border-dashed px-5 py-8 text-center"
    >
      <p className="text-sm font-medium">{title}</p>
      {children && <div className="text-[13px] text-muted-foreground">{children}</div>}
    </div>
  );
}

/** 대화 목록: 제목·고친 시각, 지우기(확인) */
function ConversationList({
  current,
  canOpen,
  onOpen,
  onDeleted,
}: {
  current: string | null;
  /** 꺼져 있으면 열 수 없고 지우기만 된다 */
  canOpen: boolean;
  onOpen(id: string): void;
  onDeleted(id: string): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const opener = useOpener();
  const [doomed, setDoomed] = useState<AiConversationMeta | null>(null);
  const list = useQuery({
    queryKey: CONVERSATIONS_KEY,
    queryFn: () => call(api.GET("/ai/conversations")),
    retry: false,
    staleTime: 0,
  });
  if (list.isPending) {
    return <p className="text-[13px] text-muted-foreground">{t("common.loading")}</p>;
  }
  if (list.error) {
    return (
      <p role="alert" className="text-[13px] text-destructive">
        {explainError(t, list.error)}
      </p>
    );
  }
  const items = list.data.conversations;
  const unreachable = list.data.unreachable ?? [];
  const title = (c: AiConversationMeta) => cleanText(c.title) || t("assistant.list.untitled");
  return (
    <div className="flex flex-col gap-2">
      {unreachable.length > 0 && (
        <p role="status" className="rounded-md bg-warning-soft px-3 py-2 text-xs text-warning-fg">
          {t("assistant.list.unreachable", { nodes: unreachable.join(", ") })}
        </p>
      )}
      {items.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">{t("assistant.list.empty")}</p>
      ) : (
        <ul aria-label={t("assistant.list.title")} className="flex flex-col divide-y">
          {items.map((c) => {
            const updated = new Date(c.updated);
            const pending = c.proposals?.pending ?? 0;
            const body = (
              <>
                <span className="min-w-0 flex-1 truncate text-[13.5px]">{title(c)}</span>
                {pending > 0 && (
                  <span className="shrink-0 rounded-full bg-muted px-1.5 text-[11px] text-muted-foreground">
                    {t("assistant.list.pending", { count: pending })}
                  </span>
                )}
                {/* 정확한 시각(공용 `Stamp` — 상대 시각을 쓰지 않는다), 긴 날짜는 풍선에 */}
                <Stamp time={updated} className="shrink-0 text-xs text-muted-foreground" />
              </>
            );
            return (
              <li key={c.id} className="flex items-center gap-1 py-1">
                {canOpen ? (
                  <button
                    type="button"
                    aria-current={c.id === current ? "true" : undefined}
                    onClick={() => onOpen(c.id)}
                    className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-left outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring aria-[current]:bg-muted"
                  >
                    {body}
                  </button>
                ) : (
                  <span className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5">{body}</span>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("assistant.list.deleteOf", { title: title(c) })}
                  onClick={(e) => opener.from(e.currentTarget, () => setDoomed(c))}
                >
                  <Trash2 />
                </Button>
              </li>
            );
          })}
        </ul>
      )}
      <ConfirmDialog
        open={doomed !== null}
        onOpenChange={(open) => !open && setDoomed(null)}
        title={t("assistant.list.deleteTitle")}
        description={t("assistant.list.deleteBody", { title: doomed ? title(doomed) : "" })}
        confirmLabel={t("common.delete")}
        returnFocus={opener.ref}
        onConfirm={async () => {
          if (!doomed) return;
          await call(api.DELETE("/ai/conversations/{id}", { params: { path: { id: doomed.id } } }));
          onDeleted(doomed.id);
          await queryClient.invalidateQueries({ queryKey: CONVERSATIONS_KEY });
        }}
      />
    </div>
  );
}

/** 맥락 칩의 글: "VM web-1" */
function contextLabel(t: ReturnType<typeof useTranslation>["t"], c: AssistantContext): string {
  return `${t(`assistant.context.${c.kind}`, { defaultValue: c.kind })} ${c.name}`;
}

export function AssistantDrawer() {
  const { t } = useTranslation();
  const me = usePrincipal();
  const admin = usePermissions().has("cluster.admin");
  const queryClient = useQueryClient();
  const { open, ask } = useAssistantState();
  const [view, setView] = useState<"chat" | "list">("chat");
  const [conversation, setConversation] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [context, setContext] = useState<AssistantContext | null>(null);
  const [sending, setSending] = useState(false);
  const [askError, setAskError] = useState<unknown>(null);
  const [showDisclosure, setShowDisclosure] = useState(false);
  const [showSent, setShowSent] = useState(false);
  // 공개를 확인하면 다시 그린다(확인은 브라우저 저장에 있다)
  const [, setAcked] = useState(0);
  // 마지막으로 받아들인 요청(팔레트의 질문·상세 화면의 맥락)
  const [seenAsk, setSeenAsk] = useState<AssistantAsk | null>(null);
  // 바로 보낼 요청(`send` — 원인 찾기의 "요약·원인 추정"): 공개를 확인해 쓸 수 있게 되면 한 번 보낸다
  const [autoSend, setAutoSend] = useState<AssistantAsk | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const end = useRef<HTMLDivElement>(null);
  const disclosure = useQuery({
    queryKey: DISCLOSURE_KEY,
    queryFn: () => call(api.GET("/ai/disclosure")),
    retry: false,
    staleTime: 30_000,
    enabled: open,
  });
  const gate = gateOf(disclosure);
  const chat = useConversation(conversation);
  const { state } = chat;
  const acknowledged =
    gate === "ready" && disclosure.data !== undefined && isAcknowledged(me.user, disclosure.data);
  const notConfigured = askError instanceof ApiError && askError.code === "ai_not_configured";
  // 승인·거절·보낸 자료 보기는 대화의 주인만
  const owner = conversation !== null && chat.owner === me.name;
  const busy = sending || state.running;
  const usable = gate === "ready" && acknowledged;
  // 설정이 바뀌어 이 대화에는 더 묻지 못한다(409) — 같은 질문으로 새 대화를 시작하게 한다
  const settingsChanged = askError instanceof ApiError && askError.code === "ai_settings_changed";

  async function send(text: string, about: AssistantContext | null) {
    const question = text.trim();
    // 공개를 확인하기 전·꺼진 상태에서는 보내지 않는다(입력 칸이 꺼져 있어도 — 팔레트가 채운 질문을 Enter로 보내지 않게)
    if (!usable || !question || sending || state.running) {
      return;
    }
    setSending(true);
    setAskError(null);
    try {
      const withContext = about ? { context: about } : {};
      if (conversation === null) {
        const made = await call(
          api.POST("/ai/conversations", { body: { question, ...withContext } }),
        );
        setConversation(made.id);
        void queryClient.invalidateQueries({ queryKey: CONVERSATIONS_KEY });
      } else {
        await call(
          api.POST("/ai/conversations/{id}/messages", {
            params: { path: { id: conversation } },
            body: { text: question, ...withContext },
          }),
        );
        chat.follow();
      }
      setDraft("");
      setContext(null);
    } catch (err) {
      setAskError(err);
      setDraft(question);
    } finally {
      setSending(false);
    }
  }

  // 열면서 건네받은 것(팔레트의 질문·상세 화면의 맥락): 새 대화로 시작한다. 질문은 입력 칸에 채워 두고 보내기는 사람이
  // 한다(처음이면 공개를 먼저 확인한다).
  if (open && ask && ask !== seenAsk) {
    setSeenAsk(ask);
    setView("chat");
    setConversation(null);
    setAskError(null);
    setContext(ask.context ?? null);
    setDraft(ask.question ?? "");
    setAutoSend(ask.send && ask.question ? ask : null);
  }
  useEffect(() => {
    if (open && ask) {
      takeAssistantAsk();
    }
  }, [open, ask]);
  useEffect(() => {
    if (autoSend && usable && !busy && conversation === null) {
      // eslint-disable-next-line react-hooks/set-state-in-effect
      setAutoSend(null);
      void send(autoSend.question ?? "", autoSend.context ?? null);
    }
    // `send`는 그리기마다 새 함수다 — 요청과 쓸 수 있음이 바뀔 때만 본다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoSend, usable]);

  // 새 글이 오면 아래로
  const tail = state.turns.at(-1);
  const scrollKey = `${state.turns.length}:${tail ? tail.text.length + tail.pendingText.length + tail.calls.length : 0}:${Object.keys(state.proposals).length}`;
  useEffect(() => {
    if (open && view === "chat") {
      end.current?.scrollIntoView?.({ block: "end" });
    }
  }, [open, view, scrollKey]);

  const close = () => setAssistantOpen(false);
  const newChat = () => {
    setConversation(null);
    setView("chat");
    setAskError(null);
    setContext(null);
    setDraft("");
    setTimeout(() => input.current?.focus());
  };
  // 근거 화면으로 갈 때: 휴대폰에서는 서랍이 화면을 다 덮으므로 닫는다(넓은 화면에서는 열어 둔다)
  const onNavigate = () => {
    if (!window.matchMedia("(min-width: 640px)").matches) {
      close();
    }
  };

  const settingsLink = (
    <Link
      to="/settings/ai"
      onClick={close}
      className="text-brand underline-offset-4 hover:underline"
    >
      {t("assistant.state.openSettings")}
    </Link>
  );
  const streamGone =
    chat.error instanceof ApiError && (chat.error.status === 403 || chat.error.status === 404);

  return (
    <Sheet open={open} onOpenChange={(next) => !next && close()}>
      <ResizableSheetContent
        name="assistant"
        size="lg"
        data-assistant
        aria-describedby={undefined}
        className="gap-0 p-0"
        onOpenAutoFocus={(e) => {
          if (input.current) {
            e.preventDefault();
            input.current.focus();
          }
        }}
        onCloseAutoFocus={(e) => {
          const button = document.querySelector<HTMLElement>("[data-assistant-button]");
          if (button) {
            e.preventDefault();
            button.focus();
          }
        }}
      >
        <header className="flex shrink-0 flex-col gap-1.5 border-b px-4 pt-3.5 pb-2.5">
          <SheetTitle className="pr-10 text-[15px] font-semibold">
            {t("assistant.title")}
          </SheetTitle>
          <div className="flex flex-wrap items-center gap-1">
            <Button type="button" variant="ghost" size="sm" onClick={newChat}>
              <Plus />
              {t("assistant.new")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-pressed={view === "list"}
              onClick={() => setView(view === "list" ? "chat" : "list")}
            >
              <History />
              {t("assistant.list.title")}
            </Button>
            <span className="flex-1" />
            {view === "chat" && conversation !== null && owner && (
              <Button type="button" variant="ghost" size="sm" onClick={() => setShowSent(true)}>
                {t("assistant.sent.open")}
              </Button>
            )}
            {gate === "ready" && (
              <Button
                type="button"
                variant="link"
                size="sm"
                className="px-1"
                onClick={() => setShowDisclosure(true)}
              >
                {t("assistant.disclosure.link")}
              </Button>
            )}
          </div>
        </header>

        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 py-4">
          {gate === "loading" && (
            <p className="text-[13px] text-muted-foreground">{t("common.loading")}</p>
          )}
          {gate === "upgrade" && (
            <StateNote title={t("assistant.state.upgrade")}>
              {t("assistant.state.upgradeBody")}
            </StateNote>
          )}
          {gate === "disabled" && (
            <StateNote title={t("assistant.state.disabled")}>
              {admin ? (
                <>
                  {t("assistant.state.disabledAdmin")} {settingsLink}
                </>
              ) : (
                t("assistant.state.disabledUser")
              )}
            </StateNote>
          )}
          {gate === "forbidden" && <StateNote title={t("assistant.state.forbidden")} />}
          {gate === "error" && (
            <p role="alert" className="text-[13px] text-destructive">
              {explainError(t, disclosure.error)}
            </p>
          )}
          {notConfigured && (
            <StateNote title={t("assistant.state.notConfigured")}>
              {admin ? (
                <>
                  {t("assistant.state.notConfiguredAdmin")} {settingsLink}
                </>
              ) : (
                t("assistant.state.notConfiguredUser")
              )}
            </StateNote>
          )}

          {view === "list" && (gate === "ready" || gate === "disabled") && (
            <ConversationList
              current={conversation}
              canOpen={gate === "ready"}
              onOpen={(id) => {
                setConversation(id);
                setView("chat");
                setAskError(null);
              }}
              onDeleted={(id) => {
                if (id === conversation) {
                  setConversation(null);
                }
              }}
            />
          )}
          {/* 꺼져 있어도 내 대화를 지울 수 있다 */}
          {view === "chat" && gate === "disabled" && (
            <ConversationList
              current={null}
              canOpen={false}
              onOpen={() => {}}
              onDeleted={(id) => {
                if (id === conversation) {
                  setConversation(null);
                }
              }}
            />
          )}

          {view === "chat" && gate === "ready" && (
            <>
              {conversation === null && !busy && (
                <div className="flex flex-col gap-1.5 py-6 text-center">
                  <p className="text-sm font-medium">{t("assistant.empty.title")}</p>
                  <p className="text-[13px] text-muted-foreground">{t("assistant.empty.body")}</p>
                </div>
              )}
              {chat.loading && (
                <p className="text-[13px] text-muted-foreground">{t("common.loading")}</p>
              )}
              {chat.metaOnly && (
                <StateNote title={t("assistant.state.metaOnly")}>
                  {t("assistant.state.metaOnlyBody")}
                </StateNote>
              )}
              <ConversationView
                state={state}
                owner={owner}
                onCard={chat.setCard}
                onNavigate={onNavigate}
              />
              {chat.reconnecting && (
                <p role="status" className="text-xs text-muted-foreground">
                  {t("assistant.stream.reconnecting")}
                </p>
              )}
              {chat.error !== null && (
                <p role="alert" className="text-[13px] text-destructive">
                  {streamGone
                    ? t(
                        (chat.error as ApiError).status === 403
                          ? "assistant.stream.forbidden"
                          : "assistant.stream.gone",
                      )
                    : t("assistant.stream.lost")}
                </p>
              )}
              <div ref={end} />
            </>
          )}
        </div>

        {view === "chat" && gate === "ready" && !chat.metaOnly && (
          <form
            className="flex shrink-0 flex-col gap-2 border-t px-4 py-3"
            onSubmit={(e) => {
              e.preventDefault();
              void send(draft, context);
            }}
          >
            {askError !== null && !notConfigured && (
              <p role="alert" className="text-[13px] text-destructive">
                {explainError(t, askError)}
                {settingsChanged && (
                  <Button
                    type="button"
                    variant="link"
                    size="sm"
                    className="h-auto px-1.5 py-0 align-baseline"
                    onClick={() => {
                      const question = draft;
                      const about = context;
                      newChat();
                      setDraft(question);
                      setContext(about);
                    }}
                  >
                    {t("assistant.errors.startNew")}
                  </Button>
                )}
              </p>
            )}
            {context && (
              <span className="inline-flex max-w-full items-center gap-1 self-start rounded-full border bg-muted px-2 py-0.5 text-xs">
                <span className="truncate">
                  {t("assistant.context.about", { what: contextLabel(t, context) })}
                </span>
                <button
                  type="button"
                  aria-label={t("assistant.context.remove")}
                  onClick={() => setContext(null)}
                  className="rounded-full outline-none hover:bg-foreground/10 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <X aria-hidden className="size-3" />
                </button>
              </span>
            )}
            {/* 보내기 단추를 입력 칸 테두리 안 오른쪽 아래에 둔다 — 칸과 단추 높이가 어긋나 보이지 않게 */}
            <div className="flex items-end gap-1 rounded-lg border border-input pr-1.5 pb-1.5 focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50 has-[textarea:disabled]:opacity-60">
              <textarea
                ref={input}
                rows={2}
                value={draft}
                maxLength={8000}
                disabled={!usable}
                aria-label={t("assistant.input.label")}
                placeholder={
                  context
                    ? t("assistant.input.placeholderAbout", { what: contextLabel(t, context) })
                    : t("assistant.input.placeholder")
                }
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  // 한글 입력의 마지막 글자를 끝내는 Enter는 보내지 않는다
                  if (
                    e.key === "Enter" &&
                    !e.shiftKey &&
                    !e.nativeEvent.isComposing &&
                    e.nativeEvent.keyCode !== 229
                  ) {
                    e.preventDefault();
                    void send(draft, context);
                  }
                }}
                className="max-h-40 min-h-[2.75rem] min-w-0 flex-1 resize-none rounded-lg bg-transparent px-3 py-2 text-[13.5px] outline-none placeholder:text-muted-foreground"
              />
              {state.running && conversation !== null ? (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() =>
                    void call(
                      api.POST("/ai/conversations/{id}/cancel", {
                        params: { path: { id: conversation } },
                      }),
                    ).catch(setAskError)
                  }
                >
                  <Square />
                  {t("assistant.input.stop")}
                </Button>
              ) : (
                <Button
                  type="submit"
                  size="sm"
                  disabled={!usable || sending || draft.trim() === ""}
                >
                  {t("assistant.input.send")}
                </Button>
              )}
            </div>
            <p className="text-[11.5px] text-muted-foreground">{t("assistant.input.hint")}</p>
          </form>
        )}

        {gate === "ready" && disclosure.data && !acknowledged && open && (
          <DisclosureDialog
            disclosure={disclosure.data}
            onAccept={() => {
              acknowledge(me.user, disclosure.data);
              setAcked((n) => n + 1);
              setTimeout(() => input.current?.focus());
            }}
            onClose={close}
          />
        )}
        {showDisclosure && disclosure.data && (
          <DisclosureDialog disclosure={disclosure.data} onClose={() => setShowDisclosure(false)} />
        )}
        {showSent && conversation !== null && (
          <SentDialog conversation={conversation} onClose={() => setShowSent(false)} />
        )}
      </ResizableSheetContent>
    </Sheet>
  );
}
