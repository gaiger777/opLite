// js-yaml은 타입 정의를 싣지 않는다. 이 앱이 쓰는 부분만 적는다.
declare module "js-yaml" {
  export interface Schema {
    extend(more: { implicit?: unknown[]; explicit?: unknown[] }): Schema;
  }
  export const CORE_SCHEMA: Schema;
  export const types: { merge: unknown };
  export class Type {
    constructor(
      tag: string,
      options: {
        kind: "scalar";
        resolve(data: string | null): boolean;
        construct(data: string): unknown;
      },
    );
  }
  export class YAMLException extends Error {
    reason: string;
    mark?: { line: number; column: number };
  }
  export function loadAll(text: string, iterator: null, options?: { schema?: Schema }): unknown[];
}
