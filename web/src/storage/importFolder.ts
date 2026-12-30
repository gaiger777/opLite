// 풀 가져오기 폴더(계획 97): 노드가 실시간 상태(`status.pools[풀].import_files`)로 알린 `<풀 루트>/import/`의 파일. 서버의
// `GET /storage-pools/{key}/import-files`와 같은 셈(온라인 노드, 준비된 풀 상태, 풀 id가 같은 상태만, 이름으로 합침)이라 목록을
// 따로 묻지 않는다.
import type { components } from "@/api/schema";
import type { Node, StoragePool } from "@/api/types";
import { holdsFiles } from "@/storage/pools";

type Schemas = components["schemas"];

export const POOL_IMPORT_FILES = "pool-import-files";

/** 서버와 같은 순서(바이트 순 — 대문자가 먼저) */
const byName = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

export interface ImportFile {
  pool: string;
  name: string;
  size: number;
  format: Schemas["ImportFileFormat"];
  /** 파일을 보는 온라인 노드 이름(이름 순) */
  nodes: string[];
}

/** 가져오기 폴더가 있는 풀(디렉터리·NFS·CephFS) */
export function hasImportFolder(pool: StoragePool): boolean {
  return holdsFiles(pool.spec.backend.kind);
}

/** 풀마다(이름 순) 가져오기 폴더 파일(이름 순). `iso`면 ISO만, 아니면 ISO가 아닌 것만. */
export function importFiles(
  pools: readonly StoragePool[],
  nodes: readonly Node[],
  iso: boolean,
): ImportFile[] {
  const online = [...nodes].filter((n) => n.status.online).sort((a, b) => byName(a.name, b.name));
  const out: ImportFile[] = [];
  for (const pool of [...pools].filter(hasImportFolder).sort((a, b) => byName(a.name, b.name))) {
    const seenFiles = new Map<string, ImportFile>();
    for (const node of online) {
      const state = node.status.pools?.[pool.name];
      if (!state || state.pool_id !== pool.id || !state.ready) {
        continue;
      }
      for (const f of state.import_files ?? []) {
        if ((f.format === "iso") !== iso) {
          continue;
        }
        const seen = seenFiles.get(f.name);
        if (seen) {
          seen.nodes.push(node.name);
        } else {
          seenFiles.set(f.name, {
            pool: pool.name,
            name: f.name,
            size: f.size_bytes,
            format: f.format,
            nodes: [node.name],
          });
        }
      }
    }
    out.push(...[...seenFiles.values()].sort((a, b) => byName(a.name, b.name)));
  }
  return out;
}

/** 알아본 형식에서 원본 형식(모르면 null — 사람이 고른다) */
export function sourceFormatOfImport(
  format: Schemas["ImportFileFormat"],
): Schemas["SourceFormat"] | null {
  return format === "qcow2" || format === "vmdk"
    ? format
    : format === "raw" || format === "iso"
      ? "raw"
      : null;
}

/** 고르기 칸의 값(`풀/파일`) */
export function importKey(f: Pick<ImportFile, "pool" | "name">): string {
  return `${f.pool}/${f.name}`;
}

/** `POST /volumes/import/pool-file` 본문 */
export function poolFileBody(
  v: { name: string; pool: string; file: ImportFile },
  iso: boolean,
  sourceFormat: Schemas["SourceFormat"],
  format: Schemas["ImageFormat"],
  /** 이미지 라이브러리의 이미지로(계획 116 — 디스크만) */
  image = false,
): Schemas["PoolFileImportRequest"] {
  return {
    name: v.name,
    pool: v.pool,
    source_pool: v.file.pool,
    file: v.file.name,
    ...(iso ? { content: "iso" as const } : { source_format: sourceFormat, format }),
    ...(!iso && image && { image: true }),
  };
}
