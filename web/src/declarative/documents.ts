// 편집기에 넣을 매니페스트 문서들: 세트가 저장한 파일 값, 현재 설정, 연 파일.
import type { ApplySet, Manifest } from "@/declarative/api";
import { manifestKind } from "@/declarative/compare";
import { toYaml } from "@/declarative/toYaml";
import { secretMark } from "@/history/diff";

const APPLY_SET = "orbivisor.io/apply-set";
const MANAGED_BY = "orbivisor.io/managed-by";

/** 저장한 비밀 표시(`{$secret}`)를 "저장된 값 유지"(`secretRef`)로 */
function keepSecrets(value: unknown, path: string): unknown {
  if (secretMark(value) !== null) {
    return { secretRef: path };
  }
  if (Array.isArray(value)) {
    return value.map((v, i) => keepSecrets(v, `${path}.${i}`));
  }
  if (typeof value === "object" && value !== null) {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => [k, keepSecrets(v, `${path}/${k}`)]),
    );
  }
  return value;
}

/** 세트가 저장한 파일 값을 다시 문서로(비밀은 저장된 값 유지) */
export function declaredDocuments(set: ApplySet): Manifest[] {
  return (set.status.objects ?? []).map((o) => {
    const declared = (o.declared ?? {}) as {
      metadata?: object;
      spec?: object | null;
      state?: Manifest["state"];
    };
    const kind = manifestKind(o.kind);
    return {
      apiVersion: "orbivisor.io/v1",
      kind,
      metadata: { name: o.name, ...declared.metadata },
      ...(declared.spec && { spec: keepSecrets(declared.spec, `${kind}/${o.name}`) }),
      ...(declared.state && { state: declared.state }),
    } as Manifest;
  });
}

/** 이 리소스를 이미 관리하는 것: 세트 이름 또는 Terraform */
export function managedBy(doc: Manifest): { set?: string; terraform?: boolean } {
  const labels = doc.metadata.labels ?? {};
  return {
    ...(labels[APPLY_SET] && { set: labels[APPLY_SET] }),
    ...(labels[MANAGED_BY] === "terraform" && { terraform: true }),
  };
}

/** 관리 표시 레이블을 뺀다(서버가 적용할 때 새 세트의 것으로 단다 — 파일에 남기면 다른 세트에서 드리프트로 보인다). */
export function withoutOwner(doc: Manifest): Manifest {
  const labels = Object.fromEntries(
    Object.entries(doc.metadata.labels ?? {}).filter(([k]) => k !== APPLY_SET && k !== MANAGED_BY),
  );
  const metadata = { ...doc.metadata, labels };
  if (Object.keys(labels).length === 0) {
    delete (metadata as { labels?: object }).labels;
  }
  return { ...doc, metadata };
}

/** 문서를 가리키는 열쇠. 폴더는 트리(`spec.kind`)와 경로까지 본다 — 같은 이름의 폴더가 여럿일 수 있다(서버 `key_of_doc`). */
export function docKey(doc: Manifest): string {
  if (doc.kind !== "Folder") {
    return `${doc.kind} ${doc.metadata.name}`;
  }
  const tree = (doc.spec as { kind?: string } | undefined)?.kind ?? "";
  const parent = (doc.metadata.folder ?? "").replace(/\/+$/, "");
  return `Folder ${tree}:${parent}/${doc.metadata.name}`;
}

/** 편집기 글 뒤에 문서를 잇는다. */
export function appendText(text: string, more: string): string {
  const head = text.trimEnd();
  const body = /^\s*---/.test(more) ? more : `---\n${more}`;
  return head ? `${head}\n${body}` : body;
}

/** 한 번에 여는 파일의 크기 한도(CLI가 읽는 것과 같다) */
export const MAX_FILE_BYTES = 8 << 20;

/** 연 파일들을 편집기 글로(이름 차례 — CLI가 폴더를 읽는 차례와 같다). JSON은 YAML로 바꾼다. */
export async function filesText(files: readonly File[]): Promise<string> {
  let out = "";
  for (const file of [...files].sort((a, b) => (a.name < b.name ? -1 : 1))) {
    let text = await file.text();
    if (file.name.toLowerCase().endsWith(".json")) {
      const parsed = JSON.parse(text) as unknown;
      text = toYaml(Array.isArray(parsed) ? parsed : [parsed]);
    }
    out = appendText(out, text);
  }
  return out;
}
