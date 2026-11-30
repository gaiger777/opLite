import { createContext, useContext, useMemo } from "react";
import { useNavigate, useSearchParams } from "react-router";

/**
 * 처음 설정 도우미의 단계(계획 80-8 — 설계 §6). 판정은 설정 화면의 `SetupGuide`가 한다. 클러스터 이름·시간대와 관리
 * 네트워크는 조인된 클러스터면 늘 끝난 것이라(할 일이 없다) 뺐다(리뷰 1 중요 3 — 서버 설정이 생기면 다시 넣는다).
 */
export const SETUP_STEPS = ["pool", "network", "backup", "notify"] as const;
export type SetupStep = (typeof SETUP_STEPS)[number];

/** 도우미가 연 만들기 대화상자(마법사 모드)가 아는 것 */
export interface SetupMode {
  step: SetupStep;
  /** 1부터 */
  index: number;
  total: number;
  /** 대화상자를 닫았다. 만들었으면 도우미(설정 화면)로 돌아가고, 아니면 이 화면에 남아 표시만 지운다. */
  finish(created: boolean): void;
}

const SetupModeContext = createContext<SetupMode | null>(null);

/**
 * `?setup=<단계>`로 들어온 화면(도우미의 "시작": `/storage-pools?create=1&setup=pool`)에서 만들기 대화상자를 마법사
 * 모드로 연다 — `FormDialog`가 단계 표시를 보이고, 만들면 도우미로 돌아간다. 화면마다 대화상자를 고치지 않는다.
 */
export function SetupModeProvider({ children }: { children: React.ReactNode }) {
  const [params, setParams] = useSearchParams();
  const navigate = useNavigate();
  const wanted = params.get("setup");
  const index = SETUP_STEPS.indexOf(wanted as SetupStep);
  const mode = useMemo<SetupMode | null>(
    () =>
      index < 0
        ? null
        : {
            step: SETUP_STEPS[index]!,
            index: index + 1,
            total: SETUP_STEPS.length,
            finish(created) {
              if (created) {
                void navigate("/settings");
              } else {
                setParams(
                  (p) => {
                    p.delete("setup");
                    return p;
                  },
                  { replace: true },
                );
              }
            },
          },
    [index, navigate, setParams],
  );
  return <SetupModeContext.Provider value={mode}>{children}</SetupModeContext.Provider>;
}

/** 지금 대화상자가 도우미의 마법사 모드인지(아니면 null) */
export function useSetupMode() {
  return useContext(SetupModeContext);
}
