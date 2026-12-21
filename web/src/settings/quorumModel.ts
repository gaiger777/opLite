/**
 * 정족수 미리보기(계획 142-5)의 순수 계산. 서버 규칙을 옮긴 것이다: 투표 멤버 수는 `voters::odd_limit`, 대기 learner 수는
 * `STANDBY_LEARNERS`, 노드 2대 넘겨받기는 `twonode::pair_of`(위트니스 없이 멤버가 꼭 둘).
 */

/** 실제 투표 멤버 수: 상한과 노드 수 가운데 작은 것 이하의 가장 큰 홀수 — 서버 `voters::odd_limit` */
export function oddVoters(limit: number, nodes: number): number {
  const n = Math.max(1, Math.min(limit, nodes));
  return n % 2 === 0 ? n - 1 : n;
}

/** 투표 멤버 밖에서 대기 learner가 되는 노드 수 — 서버 `voters::STANDBY_LEARNERS` */
const STANDBY_LEARNERS = 2;

export type Role = "voter" | "witness" | "learner" | "observer";

export interface QuorumInput {
  /** 일반 노드 수(위트니스 빼고) */
  nodes: number;
  /** 투표 멤버 상한(3·5) */
  limit: number;
  witness: boolean;
  /** 노드마다 강제 차단(전원 끄기) 방법이 있다 */
  fencing: boolean;
}

/**
 * 경우마다의 결과: 계속 돎, 대기 노드가 넘겨받음(강제 차단), 손으로 올려야 함, 관리가 멈춤.
 * `stops`라도 이미 도는 일반 VM은 계속 돈다.
 */
export type Outcome = "ok" | "takeover" | "manual" | "stops";

export type CaseId =
  "oneDown" | "standbyDown" | "twoDown" | "twoInTurn" | "leaderDown" | "split" | "pairSplit";

export interface QuorumCase {
  id: CaseId;
  outcome: Outcome;
}

export interface QuorumPreview {
  /** 멤버마다의 역할(투표 멤버가 앞, 위트니스는 투표 멤버 가운데 마지막) */
  roles: Role[];
  voters: number;
  /** 노드 2대 넘겨받기 모드 */
  pair: boolean;
  cases: QuorumCase[];
}

export function quorumPreview({ nodes, limit, witness, fencing }: QuorumInput): QuorumPreview {
  const members = nodes + (witness ? 1 : 0);
  const voters = oddVoters(limit, members);
  const regularVoters = voters - (witness ? 1 : 0);
  const learners = Math.min(STANDBY_LEARNERS, members - voters);
  const roles: Role[] = [
    ...Array<Role>(regularVoters).fill("voter"),
    ...(witness ? (["witness"] as Role[]) : []),
    ...Array<Role>(learners).fill("learner"),
    ...Array<Role>(members - voters - learners).fill("observer"),
  ];
  const pair = nodes === 2 && !witness;
  // 투표 멤버가 셋 이상이면 과반을 잃지 않는 만큼 견딘다. 노드 2대는 대기 노드가 강제 차단 뒤 넘겨받는다.
  const tolerates = (voters - 1) / 2;
  const takeover: Outcome = fencing ? "takeover" : "manual";
  const cases: QuorumCase[] =
    nodes === 1
      ? [{ id: "oneDown", outcome: "stops" }]
      : pair
        ? [
            { id: "standbyDown", outcome: "ok" },
            { id: "leaderDown", outcome: takeover },
            // 갈라지면 주 노드는 혼자 과반이라 계속 돈다. 대기 노드가 주 노드의 BMC에 닿으면 끄고 넘겨받는다.
            { id: "pairSplit", outcome: fencing ? "takeover" : "ok" },
          ]
        : [
            { id: "oneDown", outcome: tolerates >= 1 ? "ok" : "stops" },
            { id: "leaderDown", outcome: tolerates >= 1 ? "ok" : "stops" },
            ...(members >= 3
              ? [
                  { id: "twoDown" as const, outcome: (tolerates >= 2 ? "ok" : "stops") as Outcome },
                  // 투표 멤버가 꺼지고 30초 넘게 지나면 리더가 대기 learner로 바꾼다 — 그 뒤 하나 더 꺼져도 과반이 남는다
                  {
                    id: "twoInTurn" as const,
                    outcome: (tolerates >= 2 || (tolerates >= 1 && learners >= 1)
                      ? "ok"
                      : "stops") as Outcome,
                  },
                ]
              : []),
            { id: "split", outcome: tolerates >= 1 ? "ok" : "stops" },
          ];
  return { roles, voters, pair, cases };
}
