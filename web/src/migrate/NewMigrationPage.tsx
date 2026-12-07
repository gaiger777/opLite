import { lazy, type ReactNode, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { withoutSecrets } from "@/composer/draft";
import { startOvaUpload } from "@/imports/ova";
import type { FlowHost } from "@/migrate/create/common";
import { ImportTarget } from "@/migrate/create/ImportTarget";
import { MigrationCreate } from "@/migrate/create/MigrationCreate";
import { loadMigrateCreateStrings } from "@/migrate/create/strings";
import { missingPrivilege, type SourceId, SOURCES, sourceOf } from "@/migrate/sources";
import type { UploadState } from "@/storage/upload";

// 작성기 문구(`migrateCreate.*`·작성기·빌더 문구)는 처음 열 때 받는다 — 받을 때까지 기다리는 문(코드는 이 조각에 함께)
const StringsReady = lazy(() =>
  loadMigrateCreateStrings().then(() => ({
    default: ({ children }: { children: ReactNode }) => children,
  })),
);

/** 이 탭에 남기는 초안(원본마다 고친 값 — 비밀·파일·읽은 목록은 빼고, 만들면 지움) */
export const MIGRATION_DRAFT = "migrations:new";

type Kept = Partial<Record<SourceId, unknown>>;

function readKept(): Kept {
  try {
    return (JSON.parse(sessionStorage.getItem(MIGRATION_DRAFT) ?? "null") as Kept | null) ?? {};
  } catch {
    return {};
  }
}

/** 탭 초안에 남길 꼴: 고른 파일·ESXi에서 읽은 VM 목록은 남기지 않는다(비밀번호는 `withoutSecrets`가 뺀다) */
function forStorage(kept: Kept): Kept {
  const out: Kept = { ...kept };
  if (out.ova) {
    out.ova = { ...(out.ova as object), file: null };
  }
  if (out.esxi) {
    out.esxi = { ...(out.esxi as object), rows: [], browsed: false };
  }
  return withoutSecrets(out);
}

/** 원본마다 고친 값(메모리 — 비밀 포함)과 그 탭 초안. 처음 연 패널은 처음 붙는 작성기에만. */
class Drafts {
  private kept: Kept = readKept();
  private fresh = true;

  get(id: SourceId): unknown {
    return this.kept[id];
  }

  put(id: SourceId, v: unknown) {
    this.kept[id] = v;
    this.save();
  }

  forget(id: SourceId) {
    delete this.kept[id];
    this.save();
  }

  /** 처음 붙는 작성기인가(원본을 고르면 끝난다) */
  first(): boolean {
    return this.fresh;
  }

  moved() {
    this.fresh = false;
  }

  private save() {
    try {
      sessionStorage.setItem(MIGRATION_DRAFT, JSON.stringify(forStorage(this.kept)));
    } catch {
      // 저장소 없음·꽉 참: 남기지 않는다
    }
  }
}

/** 옛 마법사 단계(`?step=`) → 작성기 패널(`?panel=`) */
const STEP_PANEL: Partial<Record<SourceId, Record<string, string>>> = {
  vmware: {
    connect: "connection",
    vms: "vms",
    target: "storage",
    method: "policy",
    confirm: "check",
  },
  ova: { upload: "file" },
  disk: { upload: "volume", spec: "compute" },
  esxi: { connect: "connection", vms: "vm" },
  orbivisor: { connect: "connection", vms: "vms", target: "pool" },
};

/**
 * 이전 › 이전·가져오기 › 새 이전(계획 80 §5 → 만들기 개편 CX-10 — 작성기 화면): 첫 패널은 원본 카드(가상화 플랫폼 / 파일 /
 * Orbivisor)이고, 아래는 고른 원본의 연결·VM 고르기·VM 꼴(VM 패널 묶음) 패널, 오른쪽은 요약·만들기 줄이다. 고른 원본은 주소
 * (`?source=` — 옛 `/vmware-migrations/-new`가 `?source=vmware`로 온다)에, 처음 열 패널은 `?panel=`(옛 `?step=`도)에 둔다.
 * 원본을 바꿔도 원본마다 고친 값은 이 화면이 메모리에 쥐고(ESXi 비밀번호 포함), 이 탭에는 비밀 없이 남긴다(새로 고침).
 * OVA·ESXi는 가져오기를 만든 뒤 같은 자리에서 대상 맞추기(`?import=`)로 잇는다. 늦게 읽는 조각이다.
 */
export function NewMigrationPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const asked = sourceOf(params.get("source"));
  const usable = (id: SourceId | undefined) => {
    const s = sourceOf(id);
    return s && !s.soon && !missingPrivilege(s, perms) ? s : undefined;
  };
  const source = usable(asked?.id) ?? SOURCES.find((s) => usable(s.id));
  const importing = params.get("import");
  // 처음 연 패널(한 번 읽고 주소에서 지운다)
  const [start] = useState(() => {
    const step = params.get("step");
    const panel =
      params.get("panel") ?? (step ? STEP_PANEL[source?.id ?? "vmware"]?.[step] : undefined);
    return { source: source?.id, panel: panel ?? (step === "source" ? "source" : undefined) };
  });
  useEffect(() => {
    if (params.has("step") || params.has("panel")) {
      setParams(
        (p) => {
          const next = new URLSearchParams(p);
          next.delete("step");
          next.delete("panel");
          return next;
        },
        { replace: true },
      );
    }
    // 처음 한 번
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [drafts] = useState(() => new Drafts());
  const [upload, setUpload] = useState<UploadState | null>(null);

  const choose = (id: SourceId) => {
    drafts.moved();
    // 카드를 누를 때마다 기록이 쌓이지 않게 주소를 바꿔 쓴다(리뷰 C4)
    setParams(
      (p) => {
        const next = new URLSearchParams(p);
        next.set("source", id);
        next.delete("import");
        return next;
      },
      { replace: true },
    );
  };
  // 작성기는 붙을 때 한 번 읽는다(원본마다 `key`로 다시 붙는다) — 늘 지금 쥔 값을 건넨다
  const host: FlowHost | null = source
    ? {
        kept: drafts.get(source.id),
        panel: drafts.first() && start.source === source.id ? start.panel : undefined,
        onChange: (v) => drafts.put(source.id, v),
        onSource: choose,
        onDone: () => drafts.forget(source.id),
      }
    : null;

  if (!source || !host) {
    return (
      <div className="flex flex-col gap-5">
        <PageHeader title={t("migrations.wizard.title")} />
        <p role="alert" className="text-sm text-destructive">
          {t("migrations.noSource")}
        </p>
      </div>
    );
  }
  return (
    <Suspense fallback={<ListPending error={null} />}>
      <StringsReady>
        {importing ? (
          <ImportTarget
            name={importing}
            upload={source.id === "ova" ? upload : null}
            onRetry={() => {
              setUpload(null);
              choose(source.id);
            }}
            onDone={() => drafts.forget(source.id)}
          />
        ) : (
          <MigrationCreate
            key={source.id}
            source={source.id}
            host={host}
            sendOva={(file, name) => {
              setUpload({ kind: "sending", percent: 0 });
              startOvaUpload(
                file,
                name,
                t,
                (imp) => void navigate(`/imports/${encodeURIComponent(imp)}`),
                setUpload,
              );
            }}
          />
        )}
      </StringsReady>
    </Suspense>
  );
}
