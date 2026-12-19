// 원인 찾기(계획 138-3) 화면 주소: 경보 행·실패한 작업 서랍·노드·VM 머리 메뉴가 같은 꼴로 연다.

export type DiagnoseKind = "vm" | "node" | "task" | "alert";

/** `/diagnose?kind=&id=`(경보는 경보 키 `<규칙 id>/<대상 종류>/<대상 id>[/…]`) */
export function diagnoseHref(kind: DiagnoseKind, id: string): string {
  return `/diagnose?${new URLSearchParams({ kind, id }).toString()}`;
}

/** 경보 키(서버 `AlertSubject::key`와 같은 꼴): 규칙 id + 대상 종류·id(+ 포트, + 부품) */
export function alertKey(alert: {
  rule: string;
  subject: { kind: string; id: string; port?: string; component?: string };
}): string {
  const base = `${alert.rule}/${alert.subject.kind}/${alert.subject.id}`;
  if (alert.subject.port) {
    return `${base}/${alert.subject.port}`;
  }
  return alert.subject.component ? `${base}/hw/${alert.subject.component}` : base;
}
