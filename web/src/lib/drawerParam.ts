import { useCallback, useMemo } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router";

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
  return useMemo(() => ({ value, tab, open, setTab, close }), [value, tab, open, setTab, close]);
}
