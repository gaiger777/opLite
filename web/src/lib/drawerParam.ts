import { useCallback, useEffect, useMemo, useRef } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router";
import { toast } from "sonner";

/** 상세 서랍의 탭 쿼리 키(`?pool=local&tab=settings`) */
export const DRAWER_TAB = "tab";

/**
 * 목록 화면의 상세 서랍 주소(계획 85 틀 T2 규칙 5 — `?pool=<이름>`·`?network=<이름>`): 주소로 바로 열리고 링크를 나눌 수 있다.
 * 열기는 기록을 하나 더해 "뒤로"가 서랍을 닫는다. 닫기는 이 화면에서 연 서랍이면 그 기록으로 돌아가고(뒤로 가기와 같다 —
 * "앞으로"가 다시 연다), 주소로 바로 들어온 서랍이면 기록을 바꿔 쓴다(뒤로 가기가 서랍을 다시 열지 않게). 탭 바꾸기는 기록을
 * 바꿔 쓴다.
 */
export function useDrawerParam(key: string) {
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const navigate = useNavigate();
  const value = params.get(key);
  const tab = value === null ? null : params.get(DRAWER_TAB);
  const pushed = (location.state as { drawer?: string } | null)?.drawer === key;
  const open = useCallback(
    (name: string, nextTab?: string) =>
      setParams(
        (prev) => {
          const p = new URLSearchParams(prev);
          p.set(key, name);
          if (nextTab) {
            p.set(DRAWER_TAB, nextTab);
          } else {
            p.delete(DRAWER_TAB);
          }
          return p;
        },
        { state: { drawer: key } },
      ),
    [key, setParams],
  );
  const setTab = useCallback(
    (next: string) =>
      setParams(
        (prev) => {
          const p = new URLSearchParams(prev);
          p.set(DRAWER_TAB, next);
          return p;
        },
        { replace: true, state: location.state },
      ),
    [setParams, location.state],
  );
  // 주소에서 서랍을 뺀다(기록을 바꿔 쓴다) — 없는 대상의 주소를 지울 때
  const dismiss = useCallback(
    () =>
      setParams(
        (prev) => {
          const p = new URLSearchParams(prev);
          p.delete(key);
          p.delete(DRAWER_TAB);
          return p;
        },
        { replace: true },
      ),
    [setParams, key],
  );
  const close = useCallback(() => {
    if (pushed) {
      void navigate(-1);
      return;
    }
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        p.delete(key);
        p.delete(DRAWER_TAB);
        return p;
      },
      { replace: true },
    );
  }, [pushed, navigate, setParams, key]);
  return useMemo(
    () => ({ value, tab, open, setTab, close, dismiss }),
    [value, tab, open, setTab, close, dismiss],
  );
}

/**
 * 서랍 주소의 대상(이름으로 찾음)과 그 삶(계획 85-5 리뷰 1):
 * - 목록을 다 읽었는데 그 이름이 없으면(지운 대상의 링크·잘못 친 주소) 주소에서 빼고 `missing` 글을 알린다 — 나중에 같은 이름으로
 *   만든 대상이 저절로 열리지 않게. 열려 있던 대상이 지워졌으면 알림 없이 닫는다.
 * - 서랍이 닫히면(닫기 단추·Esc·뒤로 가기 무엇이든 — 주소에서 빠지면) 포커스를 연 단추로, 그 단추가 없으면(지운 줄) 목록 제목으로
 *   돌려준다(`fallback`은 그 요소의 id).
 */
export function useDrawerTarget<T extends { name: string }>(
  drawer: { value: string | null; dismiss(): void },
  items: readonly T[] | undefined,
  {
    back,
    opener,
    fallback,
    missing,
  }: {
    back(): void;
    opener: { current: HTMLElement | null };
    fallback: string;
    missing(name: string): string;
  },
): T | undefined {
  const target = drawer.value === null ? undefined : items?.find((i) => i.name === drawer.value);
  const seen = useRef<string | null>(null);
  const was = useRef<string | null>(drawer.value);
  const latest = useRef({ back, opener, fallback, missing, dismiss: drawer.dismiss });
  useEffect(() => {
    latest.current = { back, opener, fallback, missing, dismiss: drawer.dismiss };
  });
  const found = target !== undefined;
  const loaded = items !== undefined;
  useEffect(() => {
    const { back, opener, fallback, missing, dismiss } = latest.current;
    const value = drawer.value;
    if (value === null) {
      if (was.current !== null) {
        if (opener.current?.isConnected) {
          back();
        } else {
          // 연 줄이 사라졌다(지움) — 목록 제목으로
          setTimeout(() => {
            const el = document.getElementById(fallback);
            if (el && !el.contains(document.activeElement)) {
              el.tabIndex = -1;
              el.focus();
            }
          });
        }
      }
      was.current = null;
      seen.current = null;
      return;
    }
    was.current = value;
    if (found) {
      seen.current = value;
      return;
    }
    if (!loaded) {
      return;
    }
    if (seen.current !== value) {
      toast.error(missing(value));
    }
    seen.current = null;
    dismiss();
  }, [drawer.value, found, loaded]);
  return target;
}
