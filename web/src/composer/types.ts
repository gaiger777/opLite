// 흐름 계약(만들기 개편 설계 §4.6): 흐름은 값 꼴 `V`(지금 폼의 값 꼴 그대로)와 패널·검사·요청 함수를 주고, 작성기(`Composer`)가
// 캔버스·고르기 창·rail·만들기·되돌리기·목록으로 보기·요청 보기를 그린다. 패널은 그 값 위의 보기일 뿐이다.
import type { ReactNode } from "react";

import type { Permissions } from "@/auth/permissions";
import type { Problem } from "@/composer/problems";

/** 흐름이 읽는 것: 세상(`useList` 목록 — 지금 폼이 읽는 것 그대로)·권한·폴더 자리. `ready` 전에는 패널이 "읽는 중"이다. */
export interface CreateCtx<W> {
  world: W;
  perms: Pick<Permissions, "has">;
  /** 만들 폴더(목록·폴더 보기의 자리) */
  folder: string;
  ready: boolean;
}

/** 고르기 창 안의 내용이 받는 것 */
export interface PickerProps<V, W> {
  v: V;
  ctx: CreateCtx<W>;
  /** 값을 바꾼다(창은 열린 채 — 여럿 고르기·칸 치기). */
  set(next: V): void;
  /** 값을 바꾸고 창을 닫는다(목록·카드에서 하나 고름, 작은 폼 적용). */
  choose(next: V): void;
  close(): void;
  /** 만들기를 눌렀는지 — 전에는 빈 칸의 오류를 감춰도 된다 */
  tried?: boolean;
}

/** 캔버스 격자 자리(1부터) */
export interface GridAt {
  col: number;
  row: number;
  /** 가로로 차지하는 칸 수 */
  span?: number;
}

export interface PanelSpec<V, W> {
  id: string;
  title: string;
  /** 값 한 줄 요약(빈 글이면 비었음) */
  summary(v: V, ctx: CreateCtx<W>): string;
  required?: boolean;
  /** 채웠는지(없으면 요약이 빈 글이 아님) */
  filled?(v: V): boolean;
  /** 작성기가 스스로 고른 값이면 그 이유("여유 가장 큰 풀") */
  auto?(v: V, ctx: CreateCtx<W>): string | null;
  /** 보이는지(없으면 늘) */
  visible?(v: V, ctx: CreateCtx<W>): boolean;
  at: GridAt;
  /** 창을 넓게(카드·여럿 고르기), `"xl"`은 아주 넓게(전용 — 경보 규칙 나무) */
  wide?: boolean | "xl";
  /** 더하기 칸(묶음 끝의 "＋" — 서브넷·듣개): 패널 틀·상태 칩 없이 점선 타일, 제목이 단추 글·요약이 한 줄 안내 */
  add?: boolean;
  picker(p: PickerProps<V, W>): ReactNode;
}

/** 캔버스 선(뜻이 있을 때만 — 라우터 ↔ 네트워크, VIP → 듣개 → 멤버) */
export interface LinkSpec {
  from: string;
  to: string;
}

/** 만든 것(만든 뒤 "열기"가 가는 곳) */
export interface Created {
  name: string;
  href?: string;
}

/** 서버 확인(있는 흐름만 — 설계 §1.3): 본문(없으면 묻지 않음), 묻기, 답의 문제(패널로 되돌린 것) */
export interface ServerCheckSpec<V, W, B, R> {
  body(v: V, ctx: CreateCtx<W>): B | null;
  run(body: B, signal: AbortSignal): Promise<R>;
  problems(r: R): Problem[];
  /** 모든 노드가 끝점을 아는지(없으면 늘) */
  supported?(ctx: CreateCtx<W>): boolean;
  /** 브라우저가 찾은 오류가 있어도 묻는다(본문이 따로 성립하는 미리보기 — 백업 보관 달력은 이름·풀이 없어도 된다) */
  always?: boolean;
  /**
   * 답을 그린 미리보기(계획 120 — rail의 "미리보기" 칸: 백업 보관 달력, 배치 규칙, 경보 지금 평가). 값이 바뀌어 지난 답이면
   * 작성기가 흐리게 둔다. 없으면 문제 줄만.
   */
  view?(r: R, v: V, ctx: CreateCtx<W>): ReactNode;
}

/** 내장 프리셋(설계 §7): 값만 채운다 — 머리 "프리셋"에서 고르면 지금 값 위에 덮고(되돌리기 됨) 만들지는 않는다. */
export interface Preset<V, W> {
  id: string;
  label: string;
  apply(v: V, ctx: CreateCtx<W>): V;
}

export interface ComposerSpec<V, Req, W, B = unknown, R = unknown> {
  id: string;
  title(v: V): string;
  /** 똑똑한 기본값(설계 §6) */
  initial(ctx: CreateCtx<W>): V;
  panels: PanelSpec<V, W>[];
  links?: LinkSpec[];
  /** 캔버스 열 수(기본 2) */
  cols?: number;
  problems(v: V, ctx: CreateCtx<W>): Problem[];
  /** 지금 폼의 요청 함수를 그대로 부름 — 바이트 같음 */
  request(v: V, ctx: CreateCtx<W>): Req;
  /** 지금 `api.POST(...)`·`trackTask` 그대로 */
  submit(req: Req, signal: AbortSignal): Promise<Created>;
  /**
   * 만든 것을 열 화면이 있음(`submit`이 `href`를 줌). 없으면 "만든 뒤" 고르기에 "열기"가 없고 처음은 "목록으로"다(풀·저장소·배포·받기
   * 등 — 전에는 "열기"가 닫기와 같았다).
   */
  opens?: boolean;
  sentence(v: V, ctx: CreateCtx<W>): string;
  serverCheck?: ServerCheckSpec<V, W, B, R>;
  /** 요청 보기 가리개(비밀) */
  mask?(req: Req): Req;
  /** CLI가 있는 흐름만 */
  cli?(req: Req): string;
  presets?: Preset<V, W>[];
  /** 보내기 전 한 번 더 묻기(되돌릴 수 없는 값 — 백업 잠금). 거짓이면 보내지 않는다. */
  confirm?(v: V, ctx: CreateCtx<W>): Promise<boolean>;
  /**
   * 도우미 만들기 초안(설계 §9 — CX-12): 서버가 그 리소스의 만들기 요청 꼴(`POST` 본문)로 검사한 몸을 값으로(`v`는 기본값).
   * 있는 흐름만 `?create=1&draft=<id>`의 도우미 초안을 받고, 바뀐 패널에 "도우미가 채움" 칩이 붙는다.
   */
  fromRequest?(body: unknown, v: V, ctx: CreateCtx<W>): V;
}
