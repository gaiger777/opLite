import { useEffect, useRef } from "react";
import { useSearchParams } from "react-router";

import { usePermissionsReady } from "@/auth/usePermissions";

/** `?create=1`과 함께 오는 쿼리(만들기 개편 설계 §4.7) — 흐름이 쓰는 것만 읽는다 */
export interface CreateParams {
  /** 내장 프리셋 id */
  preset?: string;
  /** "비슷하게 만들기"의 원본 키 */
  from?: string;
  /** 넘겨받은 초안 id(`composer/draft.ts`의 `takeDraft`) */
  draft?: string;
  /** 연 채로 둘 패널 id */
  panel?: string;
}

const EXTRA = ["preset", "from", "draft", "panel"] as const;

/**
 * `?create=1`로 들어오면 그 화면의 만들기 대화상자를 연다(설계 §5.1 "+ 만들기"·첫 걸음). 함께 온 `preset`·`from`·`draft`·`panel`은
 * `open`에 건넨다. 쿼리는 모두 지워서 뒤로 가기나 새로 고침이 다시 열지 않게 한다. 권한이 없으면 열지 않는다 — 내 권한
 * (`/permissions/mine`)을 읽는 동안은 정하지 않고 기다린다(그 전 `allowed`는 전역 역할로 본 값이다). `ready`가 거짓이면
 * (대화상자에 필요한 목록을 읽는 중) 기다린다.
 */
export function useCreateParam(
  open: (params: CreateParams) => void,
  allowed: boolean,
  ready = true,
) {
  const [params, setParams] = useSearchParams();
  const wanted = params.get("create") === "1";
  const permissions = usePermissionsReady();
  const latest = useRef(open);
  useEffect(() => {
    latest.current = open;
  });
  useEffect(() => {
    if (!wanted || !ready || !permissions) {
      return;
    }
    const extra: CreateParams = {};
    for (const key of EXTRA) {
      const value = params.get(key);
      if (value) {
        extra[key] = value;
      }
    }
    setParams(
      (p) => {
        for (const key of [...EXTRA, "create"]) {
          p.delete(key);
        }
        return p;
      },
      { replace: true },
    );
    if (allowed) {
      latest.current(extra);
    }
  }, [wanted, allowed, ready, permissions, params, setParams]);
}

/**
 * `?open=<id>`로 들어오면 그 화면의 서랍을 연다(토폴로지 그림에서 누른 라우터·부하 분산기). 쿼리는 지워서 뒤로 가기나
 * 새로 고침이 다시 열지 않게 한다.
 */
export function useOpenParam(open: (id: string) => void) {
  const [params, setParams] = useSearchParams();
  const wanted = params.get("open");
  const latest = useRef(open);
  useEffect(() => {
    latest.current = open;
  });
  useEffect(() => {
    if (!wanted) {
      return;
    }
    setParams(
      (p) => {
        p.delete("open");
        return p;
      },
      { replace: true },
    );
    latest.current(wanted);
  }, [wanted, setParams]);
}
