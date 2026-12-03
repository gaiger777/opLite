import { useQueryClient } from "@tanstack/react-query";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { useBlocker } from "react-router";
import { toast } from "sonner";

import { SETTINGS_KEY } from "@/api/live";
import type { Settings } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";

/**
 * 저장 막대가 저장하는 카드 하나(계획 80-8 — 설계 §6). 카드가 제 고친 값을 들고 있고, 막대는 바뀐 카드를 차례로
 * 저장한다(카드마다 `PATCH /settings` 하나 — 서버는 그대로).
 */
export interface SaveUnit {
  /** 카드 id(`card-<id>`) */
  id: string;
  /** 저장 차례(작은 것 먼저 — 화면 위에서 아래) */
  order: number;
  /** 카드 이름(막대의 "저장하지 못했습니다: …") */
  title: string;
  /** 바뀐 줄 이름. 비면 바뀐 것이 없다. */
  changes: string[];
  /** 입력 오류를 카드에 보이고 거짓을 돌려준다. 하나라도 거짓이면 아무것도 보내지 않는다. */
  validate?(): boolean;
  /**
   * 저장한다. `latest`는 바로 앞 카드의 저장까지 들어간 설정이다(그 revision으로 보낸다). 실패하면 카드에 오류를
   * 보이고 던진다.
   */
  save(latest: Settings): Promise<void>;
  /** 고친 값을 버린다(되돌리기) */
  discard(): void;
  /**
   * 클러스터 설정(`/settings`)이 아닌 제 리소스를 저장하는 카드(AI 도우미 — 계획 84): 클러스터 설정을 읽지 않은 화면에서도
   * 저장한다(`latest`는 쓰지 않는다).
   */
  own?: boolean;
}

interface DraftState {
  units: React.RefObject<Map<string, SaveUnit>>;
  /** 카드마다 바뀐 줄 이름과 저장 차례 */
  changes: Record<string, { order: number; names: string[] }>;
  report(id: string, order: number, changes: string[]): void;
  busy: boolean;
  /** 이 카드들만(없으면 바뀐 카드 모두) 차례로 저장한다 */
  run(only?: string[]): Promise<void>;
  discardAll(): void;
  result: Result | null;
  /** 저장 막대 안의 덧붙임 자리(카드가 미리 보기를 그 안에 그린다 — `useSaveBarSlot`). 막대가 없으면 null */
  slot: HTMLElement | null;
  setSlot(el: HTMLElement | null): void;
}

interface Result {
  kind: "invalid" | "failed";
  saved: string[];
  failed: string[];
}

const DraftContext = createContext<DraftState | null>(null);

/** 설정 카드들이 고친 값을 모으는 곳. 아래 `SaveBar`가 저장·되돌리기를 한다. */
export function SettingsDraftProvider({ children }: { children: React.ReactNode }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const units = useRef(new Map<string, SaveUnit>());
  const [changes, setChanges] = useState<DraftState["changes"]>({});
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Result | null>(null);
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  // 같은 틱의 두 번째 저장(Enter 두 번)을 막는다 — busy는 다음 그리기 뒤에야 단추를 막는다.
  const inFlight = useRef(false);

  const report = useCallback((id: string, order: number, list: string[]) => {
    setChanges((old) => {
      const before = old[id]?.names ?? [];
      if (before.length === list.length && before.every((c, i) => c === list[i])) {
        return old;
      }
      const next = { ...old };
      if (list.length > 0) {
        next[id] = { order, names: list };
      } else {
        delete next[id];
      }
      return next;
    });
  }, []);

  const run = useCallback(
    async (only?: string[]) => {
      if (inFlight.current) {
        return;
      }
      const ordered = (only ?? Object.keys(changes))
        .map((id) => units.current.get(id))
        .filter((unit): unit is SaveUnit => unit !== undefined)
        .sort((a, b) => a.order - b.order);
      // 모두 먼저 검사한다: 일부만 보내고 나머지를 입력 오류로 남기지 않는다.
      const invalid = ordered.filter((unit) => unit.validate && !unit.validate());
      if (invalid.length > 0) {
        setResult({ kind: "invalid", saved: [], failed: invalid.map((u) => u.title) });
        return;
      }
      inFlight.current = true;
      setBusy(true);
      setResult(null);
      const saved: string[] = [];
      const failed: string[] = [];
      for (const { id } of ordered) {
        // 앞 카드의 저장이 다시 그린 뒤의 것(새 값·새 revision)을 쓴다.
        const unit = units.current.get(id);
        const latest = queryClient.getQueryData<Settings>(SETTINGS_KEY);
        if (!unit || (!latest && !unit.own)) {
          continue;
        }
        try {
          await unit.save(latest as Settings);
          saved.push(unit.title);
        } catch {
          failed.push(unit.title);
        }
      }
      inFlight.current = false;
      setBusy(false);
      if (failed.length > 0) {
        setResult({ kind: "failed", saved, failed });
      } else if (saved.length > 0) {
        toast.success(t("settings.saved"));
      }
    },
    [changes, queryClient, t],
  );

  const discardAll = useCallback(() => {
    for (const unit of units.current.values()) {
      unit.discard();
    }
    setResult(null);
  }, []);

  const value = useMemo(
    () => ({ units, changes, report, busy, run, discardAll, result, slot, setSlot }),
    [changes, report, busy, run, discardAll, result, slot],
  );
  return <DraftContext.Provider value={value}>{children}</DraftContext.Provider>;
}

function useDraft() {
  const draft = useContext(DraftContext);
  if (!draft) {
    throw new Error("SettingsDraftProvider is missing");
  }
  return draft;
}

/** 카드가 저장 막대에 제 고친 값을 알린다. 그릴 때마다 최신 `save`·`discard`를 둔다. */
export function useSaveUnit(unit: SaveUnit) {
  const { units, report } = useDraft();
  useEffect(() => {
    units.current.set(unit.id, unit);
  });
  const key = unit.changes.join("\n");
  const { id, order } = unit;
  useEffect(() => {
    report(id, order, key === "" ? [] : key.split("\n"));
  }, [id, order, key, report]);
  useEffect(
    () => () => {
      units.current.delete(id);
      report(id, 0, []);
    },
    [id, units, report],
  );
}

/** 저장 막대가 저장하는 중인지(카드는 그동안 입력을 막는다) */
export function useSettingsBusy() {
  return useDraft().busy;
}

/** 카드에 저장하지 않은 값이 있는지 */
export function useUnsaved(id: string) {
  return useDraft().changes[id] !== undefined;
}

/**
 * 저장 막대 안의 덧붙임 자리(바뀐 것이 있어 막대가 보일 때만): 카드가 `createPortal`로 저장 전 미리 보기를 그린다(오버커밋 —
 * "할당 가능 vCPU 24 → 96"). 막대가 없으면 null.
 */
export function useSaveBarSlot() {
  return useDraft().slot;
}

/** 이 카드들만 바로 저장한다(CPU "그래도 고정") */
export function useRunSave() {
  return useDraft().run;
}

/**
 * 아래 떠 있는 저장 막대 하나(설계 §6): "바뀐 항목 n개 — 이름…" · 되돌리기 · 저장. 바뀐 것이 없으면 없다. 일부 카드가
 * 실패하면 그 카드 이름과 저장한 카드 이름을 알린다(오류는 그 카드에).
 */
export function SaveBar() {
  const { t } = useTranslation();
  const { changes, busy, run, discardAll, result, setSlot } = useDraft();
  // 저장하는 차례(화면 위에서 아래)로 늘어놓는다.
  const names = Object.values(changes)
    .sort((a, b) => a.order - b.order)
    .flatMap((c) => c.names);
  const dirty = names.length > 0;
  // 저장하지 않고 다른 화면(왼쪽 목차·사이드바)으로 가면 묻는다 — 떠나면 고친 값이 사라진다(리뷰 C5). 같은 화면의 카드
  // 이동(`#card-…`)은 묻지 않는다. 탭 닫기·새로 고침은 브라우저가 묻는다.
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      // 저장 중이면 묻지 않는다(보내는 값을 지우지 않게), 로그인으로 보내는 것(세션 끝)은 막지 않는다 — 리뷰 2 작음 13
      dirty &&
      !busy &&
      !nextLocation.pathname.startsWith("/login") &&
      currentLocation.pathname !== nextLocation.pathname,
  );
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  const leave = (
    <ConfirmDialog
      open={blocker.state === "blocked"}
      onOpenChange={(open) => {
        if (!open && blocker.state === "blocked") blocker.reset();
      }}
      title={t("settingsUi.leave.title", { count: names.length })}
      description={t("settingsUi.leave.description", { names: names.join(", ") })}
      confirmLabel={t("settingsUi.leave.confirm")}
      onConfirm={async () => {
        discardAll();
        blocker.proceed?.();
      }}
    />
  );
  if (!dirty && !result) {
    return leave;
  }
  return (
    <>
      {leave}
      <div
        role="region"
        aria-label={t("settingsUi.bar.label")}
        data-save-bar
        className="sticky bottom-20 z-20 flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl bg-foreground px-4 py-2.5 text-[13px] text-background shadow-md md:bottom-3"
      >
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          {names.length > 0 && (
            <p aria-live="polite">
              {busy
                ? t("settingsUi.bar.saving")
                : t("settingsUi.bar.changed", { count: names.length, names: names.join(", ") })}
            </p>
          )}
          <div ref={setSlot} data-save-bar-notes className="flex flex-col gap-0.5 empty:hidden" />
          {result && (
            <p role="alert" className="font-medium">
              {t(result.kind === "invalid" ? "settingsUi.bar.invalid" : "settingsUi.bar.failed", {
                names: result.failed.join(", "),
              })}
              {result.saved.length > 0 &&
                ` ${t("settingsUi.bar.partly", { names: result.saved.join(", ") })}`}
            </p>
          )}
        </div>
        {names.length > 0 && (
          <div className="flex shrink-0 items-center gap-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={discardAll}
              className="text-background hover:bg-background/15 hover:text-background"
            >
              {t("settingsUi.bar.revert")}
            </Button>
            <Button type="button" size="sm" disabled={busy} onClick={() => void run()}>
              {t("settingsUi.bar.save")}
            </Button>
          </div>
        )}
      </div>
    </>
  );
}
