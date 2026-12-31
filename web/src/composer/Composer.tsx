// 작성기(만들기 개편 설계 §4): 흐름 계약(`ComposerSpec`) 하나로 머리(제목·목록으로 보기·요청 보기·되돌리기), 가운데 캔버스(패널 —
// 누르면 붙은 고르기 창), 요약·만들기 줄(rail)을 그린다. 그릇은 둘 — 전체 화면(`page`)과 목록 위 넓은 서랍(`sheet`, 고르기 창은
// 서랍 몸에 붙음). 만들기는 늘 눌리고 막는 문제가 있으면 첫 문제 패널을 열어 그 칸으로 간다. ⌘/Ctrl+Enter 만들기, ⌘/Ctrl+Z
// 되돌리기, 바뀜은 알림 줄에.
import { Sparkles, Undo2 } from "lucide-react";
import { type ReactElement, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { SetupBanner } from "@/components/FormDialog";
import { useSideColumn } from "@/components/resize";
import { useSetupMode } from "@/components/setupMode";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Announcer, useAnnounce } from "@/composer/announce";
import { Canvas } from "@/composer/Canvas";
import { CodeSheet, type CodeTab } from "@/composer/CodeSheet";
import { CreateBar, useCreateKey } from "@/composer/CreateBar";
import { AI_CREATE_DRAFT, takeAssistantDraft } from "@/composer/draft";
import { type History, record, undo, useUndoKey } from "@/composer/history";
import { ListViewToggle, useListView } from "@/composer/ListView";
import { AddTile, Panel, type PanelState, panelState, ValueButton } from "@/composer/Panel";
import { Picker, PickerContainer } from "@/composer/Picker";
import { blocking, focusProblem, type Problem } from "@/composer/problems";
import { Rail } from "@/composer/Rail";
import { pushCreated } from "@/composer/recent";
import { ComposerStyle } from "@/composer/style";
import type { ComposerSpec, Created, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { useNarrow } from "@/composer/useNarrow";
import { useServerCheck } from "@/composer/useServerCheck";
import { useClusterFeature } from "@/flows/feature";
import { errorMessage } from "@/i18n/errors";
import { openAssistant, useAssistantAllowed } from "@/layout/assistantEntry";
import { cn } from "@/lib/utils";

/** 만든 뒤: 연다, 하나 더(같은 값에서 — 이름은 흐름의 기본값으로), 목록으로 */
export type After = "open" | "another" | "list";

/** 패널의 요소 id(값 단추·제목) */
const buttonId = (id: string) => `cx-panel-${id}`;
const headingId = (id: string) => `cx-head-${id}`;

/** 문제 글: 서버 설명이 있으면 그것, 아니면 번역 키 */
function useProblemText() {
  const { t } = useTranslation();
  return (p: Problem) => p.message ?? t(p.key, p.values);
}

export function Composer<V, Req, W, B = unknown, R = unknown>({
  spec,
  ctx,
  as = "page",
  onClose,
  listHref,
  edit = false,
  size = "xl",
  panel,
  onChange,
  action,
  draft,
  onCreated,
}: {
  spec: ComposerSpec<V, Req, W, B, R>;
  ctx: CreateCtx<W>;
  as?: "page" | "sheet";
  /** 서랍 닫기(서랍 그릇) — 만든 뒤 "목록으로"도 */
  onClose?(): void;
  /** 만든 뒤 "목록으로"(화면 그릇) */
  listHref?: string;
  /** 고치기(설계 §4.8): 단추는 "저장", "만든 뒤" 고르기 없음, 저장하면 닫음(목록으로) */
  edit?: boolean;
  /** 서랍 그릇의 크기(그림이 넓으면 `full` — 설계 §4.2) */
  size?: "xl" | "full";
  /** 처음 연 채로 둘 패널(`?panel=` — 설계 §4.7) */
  panel?: string;
  /** 값이 바뀔 때(화면 그릇의 초안 저장·떠날 때 묻기) */
  onChange?(v: V): void;
  /** 만들기 단추 글(설정을 차례로 실행하는 흐름 — Ceph·SDN): 주면 "만든 뒤" 고르기가 없다 */
  action?: string;
  /** 넘겨받은 초안 id(`?create=1&draft=`) — 도우미 초안이면(`spec.fromRequest`가 있는 흐름) 작성기가 받아 채운다 */
  draft?: string;
  /**
   * 다른 화면 위에서 연 만들기(VM 만들기의 "여기서 만들기"): 만들면 이것을 부르고 닫는다 — "만든 뒤" 고르기가 없고 화면을
   * 옮기지 않는다.
   */
  onCreated?(made: Created): void;
}) {
  const { t } = useTranslation();
  const side = useSideColumn("create", { gap: 16, className: "hidden xl:flex" });
  const navigate = useNavigate();
  const me = useOptionalPrincipal();
  const text = useProblemText();
  const narrow = useNarrow();
  // 처음 값: 흐름의 기본값, 도우미 초안이 있으면 그 위에(바뀐 패널은 "도우미가 채움")
  const [first] = useState(() => {
    const base = spec.initial(ctx);
    const asked = !edit && draft && spec.fromRequest ? takeAssistantDraft(spec.id, draft) : null;
    if (!asked || !spec.fromRequest) {
      return { v: base, filled: [] as string[] };
    }
    const v = spec.fromRequest(asked, base, ctx);
    const filled = spec.panels
      .filter((p) => p.summary(v, ctx) !== p.summary(base, ctx))
      .map((p) => p.id);
    return { v, filled };
  });
  const [hist, setHist] = useState<History<V>>(() => ({ past: [], present: first.v }));
  const v = hist.present;
  // 도우미가 채운 패널(사람이 그 패널을 고치면 칩이 빠진다)
  const [assisted, setAssisted] = useState<readonly string[]>(first.filled);
  // 사람이 고친 패널(프리셋이 바꾼 패널도): 손대지 않은 패널은 "고름" 칩 없이 둔다 — 고르지 않은 값이 "고름"으로 보이지 않게
  const [touched, setTouched] = useState<ReadonlySet<string>>(() => new Set());
  const touch = (ids: readonly string[]) =>
    setTouched((now) => (ids.every((id) => now.has(id)) ? now : new Set([...now, ...ids])));
  const assistant = useAssistantAllowed();
  const drafts = useClusterFeature(AI_CREATE_DRAFT);
  const canAssist =
    !edit && assistant && !!spec.fromRequest && drafts !== "no" && drafts !== undefined;
  const [selected, select] = useState<string | null>(panel ?? null);
  const [flashing, setFlashing] = useState<string | null>(null);
  const [said, announce] = useAnnounce();
  const [attempted, setAttempted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [code, setCode] = useState(false);
  const [after, setAfter] = useState<After>(spec.opens ? "open" : "list");
  // 처음 설정 도우미가 연 만들기(`?setup=`, 계획 80-8): 단계 띠를 보이고, 만들면 도우미로 돌아간다(`FormDialog`와 같다)
  const guide = useSetupMode();
  const setup = edit ? null : guide;
  const close = () => {
    onClose?.();
    setup?.finish(false);
  };
  const [list, toggleList] = useListView();
  // 바뀐 만들기 서랍을 닫을 때 버릴지 묻기(`CreateSheet`와 같은 규칙)
  const [asking, setAsking] = useState(false);
  // 첫 문제의 칸(고르기 창을 열 때 초점)
  const [focusField, setFocusField] = useState<string | null>(null);
  // 서랍 몸(고르기 창을 붙일 곳)
  const [body, setBody] = useState<HTMLElement | null>(null);
  const abort = useRef<AbortController | null>(null);
  useEffect(() => () => abort.current?.abort(), []);
  const changed = useRef(onChange);
  useEffect(() => {
    changed.current = onChange;
  });
  useEffect(() => changed.current?.(v), [v]);

  useEffect(() => {
    if (flashing === null) {
      return;
    }
    const timer = setTimeout(() => setFlashing(null), 1400);
    return () => clearTimeout(timer);
  }, [flashing]);

  const panels = spec.panels.filter((p) => p.visible?.(v, ctx) ?? true);
  const browser = useMemo(() => spec.problems(v, ctx), [spec, v, ctx]);
  const check = spec.serverCheck;
  const server = useServerCheck<B, R>({
    body: check ? check.body(v, ctx) : null,
    run: (b, signal) => check!.run(b, signal),
    enabled: (check?.always ?? false) || blocking(browser) === null,
    supported: check?.supported?.(ctx) ?? true,
  });
  const fromServer = check && server.check && !server.stale ? check.problems(server.check) : [];
  const all = [...browser, ...fromServer];
  const filled = (p: PanelSpec<V, W>) => p.filled?.(v) ?? p.summary(v, ctx) !== "";
  const left = panels.filter((p) => p.required && !filled(p)).length;
  // 아직 안 채운 필수 패널의 문제는 만들기를 누르기 전까지 감춘다(상태는 "필수" — 빈 폼이 처음부터 빨갛지 않게)
  const shown = attempted
    ? all
    : all.filter((x) => {
        const p = panels.find((p) => p.id === x.at);
        return !(p?.required && !filled(p));
      });

  const apply = (id: string, next: V) => {
    setHist((h) => record(h, next));
    setAssisted((a) => (a.includes(id) ? a.filter((x) => x !== id) : a));
    touch([id]);
    setFlashing(id);
    const panel = spec.panels.find((p) => p.id === id);
    if (panel) {
      announce(`${panel.title}: ${panel.summary(next, ctx)}`);
    }
  };
  const props = (p: PanelSpec<V, W>): PickerProps<V, W> => ({
    v,
    ctx,
    set: (next) => apply(p.id, next),
    choose: (next) => {
      apply(p.id, next);
      select(null);
    },
    close: () => select(null),
    tried: attempted,
  });

  function back() {
    if (hist.past.length > 0 && !busy) {
      setHist(undo);
      announce(t("composer.head.undone"));
    }
  }
  useUndoKey(back);

  /** 문제로: 그 패널의 고르기 창을 열고(목록 보기면 그 칸) 칸에 초점 */
  function goTo(p: Problem) {
    const panel = panels.find((x) => x.id === p.at);
    if (!panel) {
      focusProblem(buttonId(p.at));
      return;
    }
    if (list) {
      focusProblem(p.field ?? headingId(panel.id));
      return;
    }
    setFocusField(p.field ?? null);
    select(panel.id);
  }

  async function create() {
    setBusy(true);
    setFailure(null);
    const controller = new AbortController();
    abort.current = controller;
    try {
      if (spec.confirm && !(await spec.confirm(v, ctx))) {
        setBusy(false);
        return;
      }
      const made: Created = await spec.submit(spec.request(v, ctx), controller.signal);
      if (controller.signal.aborted) {
        return;
      }
      if (!edit) {
        announce(t("composer.create.created", { name: made.name }));
        // 만들기 판의 최근 만든 것("비슷하게" — 판은 `?from=`을 받는 흐름만 보인다)
        if (me && made.name) {
          pushCreated(me.user, { kind: spec.id, key: made.name, name: made.name });
        }
      }
      if (setup) {
        onCreated?.(made);
        onClose?.();
        setup.finish(true);
      } else if (!edit && onCreated) {
        onCreated(made);
        onClose?.();
      } else if (edit) {
        onClose?.();
        if (!onClose && listHref) {
          void navigate(listHref);
        }
      } else if (after === "another") {
        setHist({ past: [], present: spec.initial(ctx) });
        setAssisted([]);
        setTouched(new Set());
        setAttempted(false);
      } else if (after === "open" && made.href) {
        void navigate(made.href);
        // 서랍 그릇은 닫는다(목록 위에서 연 것 — 그 화면의 서랍·주소로 간다)
        onClose?.();
      } else if (onClose) {
        onClose();
      } else if (listHref) {
        void navigate(listHref);
      }
    } catch (err) {
      if (!controller.signal.aborted) {
        setFailure(errorMessage(t, err));
      }
    } finally {
      if (!controller.signal.aborted) {
        setBusy(false);
      }
    }
  }
  function tryCreate() {
    if (busy) {
      return;
    }
    setAttempted(true);
    const first = blocking(all);
    if (first) {
      announce(t("composer.panel.problems", { name: spec.title(v), count: all.length }));
      goTo(first);
      return;
    }
    void create();
  }
  useCreateKey(tryCreate);

  const title = spec.title(v);
  const blocked = attempted ? blocking(all) : null;
  /** 패널의 공통 속성(제목·문제·상태 칩·빛남) */
  const panelOf = (p: PanelSpec<V, W>) => {
    const own = shown.filter((x) => x.at === p.id);
    // 도우미가 채운 값은 작성기가 고른 것이 아니다(자동 칩 대신 "도우미가 채움")
    const why = assisted.includes(p.id) ? null : (p.auto?.(v, ctx) ?? null);
    return {
      label: p.title,
      headingId: headingId(p.id),
      problems: own,
      text,
      state: shownState(
        panelState(own, { required: p.required, filled: filled(p), auto: why !== null }),
        touched.has(p.id),
      ),
      why: why ?? undefined,
      flash: flashing === p.id,
      action: assisted.includes(p.id) ? (
        <span
          data-assisted=""
          className="inline-flex items-center gap-1 rounded-full border border-brand/40 px-1.5 text-[11px] leading-5 text-brand"
        >
          <Sparkles aria-hidden className="size-3" />
          {t("composer.panel.assisted")}
        </span>
      ) : undefined,
    };
  };
  // 다음 빈 필수 패널(창 아래 "다음 ▸")
  const nextEmpty = (id: string) =>
    panels.find((p) => p.id !== id && p.required && !filled(p))?.id ?? null;

  const canvas = (
    <Canvas
      label={title}
      cols={spec.cols}
      links={spec.links?.filter(
        (l) => panels.some((p) => p.id === l.from) && panels.some((p) => p.id === l.to),
      )}
      items={panels.map((p) => {
        const shown = panelOf(p);
        const summary = p.summary(v, ctx);
        const next = nextEmpty(p.id);
        const picker = (trigger: ReactElement) => (
          <Picker
            open={selected === p.id}
            onOpenChange={(o) => {
              setFocusField(null);
              // 다른 창이 열리며 이 창이 닫히면 그 창을 둔다
              select((now) => (o ? p.id : now === p.id ? null : now));
            }}
            returnFocus={selected === null || selected === p.id}
            title={p.title}
            wide={p.wide}
            focus={selected === p.id ? (focusField ?? undefined) : undefined}
            trigger={trigger}
          >
            {p.picker(props(p))}
            {next && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="self-end"
                onClick={() => select(next)}
              >
                {t("composer.pick.next")}
              </Button>
            )}
          </Picker>
        );
        return {
          id: p.id,
          at: p.at,
          node: p.add ? (
            picker(
              <AddTile
                id={buttonId(p.id)}
                data-panel-button=""
                label={p.title}
                hint={summary || undefined}
                disabled={busy || !ctx.ready}
              />,
            )
          ) : (
            <Panel {...shown} level={2} open={selected === p.id}>
              {picker(
                <ValueButton
                  id={buttonId(p.id)}
                  data-panel-button=""
                  label={`${p.title}: ${summary || t("composer.panel.choose")}`}
                  empty={summary === ""}
                  disabled={busy || !ctx.ready}
                >
                  <span
                    className={cn(
                      "truncate text-sm",
                      summary ? "font-medium" : "text-muted-foreground",
                    )}
                  >
                    {summary || t("composer.panel.choose")}
                  </span>
                </ValueButton>,
              )}
            </Panel>
          ),
        };
      })}
    />
  );

  // 목록으로 보기: 모든 패널의 고르기 내용을 펼친 평평한 폼(고르면 창 대신 다음 칸으로 가지 않고 그대로)
  const flat = (
    <div className="flex flex-col gap-3">
      {panels.map((p) => {
        return (
          <Panel key={p.id} {...panelOf(p)} level={2} data-list-panel={p.id}>
            {p.picker({ ...props(p), choose: (next) => apply(p.id, next), close: () => {} })}
          </Panel>
        );
      })}
    </div>
  );

  const bar = (fixed: boolean) => (
    <CreateBar
      fixed={fixed}
      busy={busy}
      failure={failure}
      blocked={blocked && text(blocked)}
      onBlocked={() => blocked && goTo(blocked)}
      onCreate={tryCreate}
      label={edit ? t("common.save") : action}
      extra={
        !edit &&
        !action &&
        !onCreated &&
        !setup && (
          <label className="flex items-center gap-2 text-sm">
            {t("composer.create.after")}
            <NativeSelect
              size="sm"
              value={after}
              disabled={busy}
              onChange={(e) => setAfter(e.target.value as After)}
            >
              {spec.opens && (
                <NativeSelectOption value="open">{t("composer.create.open")}</NativeSelectOption>
              )}
              <NativeSelectOption value="another">
                {t("composer.create.another")}
              </NativeSelectOption>
              <NativeSelectOption value="list">{t("composer.create.list")}</NativeSelectOption>
            </NativeSelect>
          </label>
        )
      }
    />
  );
  // 좁은 화면·서랍은 만들기 줄을 rail 밖 아래 고정 띠로
  const fixedBar = narrow || as === "sheet";

  const head = (heading: ReactNode) => (
    <div className="flex flex-wrap items-center gap-2">
      {heading}
      <div className={cn("ml-auto flex flex-wrap items-center gap-2", as === "sheet" && "pr-8")}>
        {spec.presets && spec.presets.length > 0 && (
          <NativeSelect
            size="sm"
            aria-label={t("composer.head.preset")}
            value=""
            disabled={busy}
            onChange={(e) => {
              const preset = spec.presets?.find((x) => x.id === e.target.value);
              if (preset) {
                const next = preset.apply(v, ctx);
                touch(
                  spec.panels
                    .filter((p) => p.summary(next, ctx) !== p.summary(v, ctx))
                    .map((p) => p.id),
                );
                setHist((h) => record(h, preset.apply(h.present, ctx)));
                announce(t("composer.head.presetApplied", { name: preset.label }));
              }
            }}
          >
            <NativeSelectOption value="">{t("composer.head.presetPick")}</NativeSelectOption>
            {spec.presets.map((x) => (
              <NativeSelectOption key={x.id} value={x.id}>
                {x.label}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
        {canAssist && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => openAssistant({ context: { kind: "create", name: spec.id } })}
          >
            <Sparkles aria-hidden />
            {t("composer.head.assist")}
          </Button>
        )}
        <ListViewToggle list={list} onToggle={toggleList} />
        <Button type="button" variant="outline" size="sm" onClick={() => setCode(true)}>
          {t("composer.head.code")}
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={hist.past.length === 0 || busy}
          onClick={back}
        >
          <Undo2 aria-hidden />
          {t("composer.head.undo")}
        </Button>
      </div>
    </div>
  );

  const content = (heading: ReactNode) => (
    <PickerContainer.Provider value={body}>
      <ComposerStyle />
      <div
        className={
          as === "page" ? "cx-page flex flex-col gap-3" : "cx-in-sheet flex flex-col gap-3"
        }
      >
        {setup && <SetupBanner setup={setup} />}
        {head(heading)}
        <Announcer text={said} />
        <div className="cx-body" style={as === "page" ? side.style : undefined}>
          {list ? flat : canvas}
          {as === "page" && side.edge}
          <Rail
            sentence={spec.sentence(v, ctx)}
            left={left}
            problems={shown}
            text={text}
            onProblem={goTo}
            server={check ? server : undefined}
            serverProblems={fromServer.length}
            preview={
              check?.view && server.check
                ? { node: check.view(server.check, v, ctx), stale: server.stale }
                : undefined
            }
            bar={fixedBar ? undefined : bar(false)}
          />
        </div>
        {fixedBar && bar(true)}
      </div>
      {code && (
        <CodeSheet
          title={t("composer.head.code")}
          description={t("composer.code.text")}
          pref="composer.code"
          onClose={() => setCode(false)}
          tabs={codeTabs(spec, v, ctx, t)}
        />
      )}
    </PickerContainer.Provider>
  );

  if (as === "sheet") {
    return (
      <Sheet
        open
        onOpenChange={(o) => {
          if (o || busy) {
            return;
          }
          // 만들기만(고치기 서랍은 묻지 않고 닫는다 — CX-5 고치기와 같게)
          if (!edit && hist.past.length > 0) {
            setAsking(true);
          } else {
            close();
          }
        }}
      >
        <SheetContent size={size} side="right" className="flex flex-col gap-3 overflow-y-auto p-4">
          <div ref={setBody} className="contents">
            {content(<SheetTitle>{title}</SheetTitle>)}
            <SheetDescription className="sr-only">{spec.sentence(v, ctx)}</SheetDescription>
          </div>
          <ConfirmDialog
            open={asking}
            onOpenChange={setAsking}
            title={t("forms.discardTitle")}
            description={t("forms.discardDescription")}
            confirmLabel={t("forms.discard")}
            onConfirm={async () => close()}
          />
        </SheetContent>
      </Sheet>
    );
  }
  return content(<h1 className="text-xl font-semibold">{title}</h1>);
}

/** 요청 보기의 탭: JSON(가린 뒤), CLI가 있는 흐름은 CLI */
function codeTabs<V, Req, W, B, R>(
  spec: ComposerSpec<V, Req, W, B, R>,
  v: V,
  ctx: CreateCtx<W>,
  t: TFunction,
): CodeTab[] {
  const req = spec.request(v, ctx);
  const shown = spec.mask ? spec.mask(req) : req;
  const tabs: CodeTab[] = [
    {
      id: "json",
      label: t("composer.code.json"),
      text: JSON.stringify(shown, null, 2),
      copyLabel: t("composer.code.copyJson"),
    },
  ];
  if (spec.cli) {
    tabs.push({
      id: "cli",
      label: t("composer.code.cli"),
      text: spec.cli(shown),
      copyLabel: t("composer.code.copyCli"),
    });
  }
  return tabs;
}

/** 보일 상태 칩: 손대지 않은 패널의 "고름"은 칩 없이(중립) — 기본값·고치기의 지금 값·도우미가 채운 값 */
function shownState(state: PanelState, touched: boolean): PanelState | undefined {
  return state === "chosen" && !touched ? undefined : state;
}
