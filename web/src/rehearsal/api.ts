// 변경 예행(계획 180): 저장하기 전에 무엇이 끊기고 멈추는지 묻는다(읽기 전용).
import { api, type ApiClient, call } from "@/api/client";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type Change = Schemas["RehearsalChange"];
export type Rehearsal = Schemas["Rehearsal"];
export type FlowLine = Schemas["FlowLine"];
export type FlowEnd = Schemas["FlowEnd"];

/** `POST /rehearsals` — 바뀜을 차례로 쌓아 지난 7일의 흐름과 견준다 */
export function rehearse(changes: Change[], client: ApiClient = api): Promise<Rehearsal> {
  return call(client.POST("/rehearsals", { body: { changes } }));
}
