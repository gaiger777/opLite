// VM 만들기의 "여기서 만들기": 고르기 창에 원하는 자원이 없으면 화면을 옮기지 않고 그 자리에서 만든다 — 네트워크·스토리지 풀은
// 그 흐름의 작성기 서랍, 보안 그룹·OS 이미지·ISO는 그 빠른 카드(서랍 안). 만든 이름은 빌더가 받아 두었다가 목록에 나타나면 그 칸에
// 놓는다(이미지·ISO는 올리기·받기가 끝나 볼륨이 생긴 뒤). 만들 권한이 없으면 단추가 없다(만들기 판과 같은 문).
import { Plus } from "lucide-react";
import { lazy, Suspense } from "react";
import { useTranslation } from "react-i18next";

import { useSettings } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { allowedEntries } from "@/composer/catalog";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { imageStore } from "@/images/library";
import { useBuilder } from "@/vmBuilder/context";

/** 여기서 만들 수 있는 것(만들기 판 종류 id와 같다) */
export type HereKind = "network" | "pool" | "security-group" | "image" | "iso";

/** 여는 중인 만들기: 무엇을, 만든 뒤 놓을 칸(`os.image`·`os.install`·`os.drivers`는 OS 고르기) */
export interface Creating {
  kind: HereKind;
  slot: string;
}

/** 단추·서랍의 이름 */
const labelKey = ({ kind, slot }: Creating) =>
  `vmBuilder.here.${slot === "os.drivers" ? "drivers" : kind}`;

/** 만든 것의 부품 id(빌더 `parts`의 id) */
export function partIdOf(kind: HereKind, name: string): string {
  switch (kind) {
    case "network":
      return `network:${name}`;
    case "pool":
      return `pool:${name}`;
    case "security-group":
      return `sg:${name}`;
    case "image":
      return `image:${name}`;
    case "iso":
      return `iso:${name}`;
  }
}

/** 만들 권한(만들기 판의 문 — 종류 쓰기나 권한) */
export function useCanCreate(): (kind: HereKind) => boolean {
  const perms = usePermissions();
  const ids = new Set(allowedEntries(perms).map((e) => e.id));
  // OS 이미지를 올리는 권한은 ISO와 같다(만들기 판의 "이미지"는 카탈로그)
  return (kind) => ids.has(kind === "image" ? "iso" : kind);
}

/** 고르기 창 아래의 "+ 새 … 만들기" 단추 */
export function CreateHereButton({ kind, slot }: Creating) {
  const { t } = useTranslation();
  const b = useBuilder();
  if (!b.canCreate(kind)) {
    return null;
  }
  return (
    <button
      type="button"
      className="flex items-center gap-1.5 self-start rounded-md px-2 py-1 text-sm font-medium text-brand hover:bg-brand/10"
      onClick={() => b.createHere({ kind, slot })}
    >
      <Plus className="size-4" aria-hidden />
      {t(labelKey({ kind, slot }))}
    </button>
  );
}

// 카드마다 늦게 받는 문구를 함께 받는다(목록 화면과 같다 — 빠뜨리면 문구의 열쇠가 그대로 보인다).
const NetworkCreate = lazy(async () => {
  const [m] = await Promise.all([
    import("@/networks/create/NetworkCreate"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.NetworkCreate };
});
const PoolCreate = lazy(() => import("@/storage/create/load").then((m) => m.loadPoolCreate()));
const SgQuick = lazy(async () => {
  const [m] = await Promise.all([
    import("@/security-groups/create/SgQuick"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.SgQuick };
});
const ImageCard = lazy(() => import("@/storage/create/load").then((m) => m.loadImageCard()));

/** 여는 중인 만들기를 그린다. `onCreated`는 만든(ISO는 올리기·받기를 시작한) 이름을 받는다. */
export function CreateHereHost({
  creating,
  onClose,
  onCreated,
}: {
  creating: Creating;
  onClose(): void;
  onCreated(name: string): void;
}) {
  const { t } = useTranslation();
  const { pools } = useBuilder().ctx;
  const settings = useSettings();
  const open = (o: boolean) => !o && onClose();
  const inSheet = (title: string, body: React.ReactNode) => (
    <Sheet open onOpenChange={open}>
      <SheetContent size="lg" className="gap-0">
        {/* 카드가 제목을 보이므로 서랍 제목은 화면 읽기에만 */}
        <SheetTitle className="sr-only">{title}</SheetTitle>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 pt-12 pb-4">{body}</div>
      </SheetContent>
    </Sheet>
  );
  let body: React.ReactNode;
  switch (creating.kind) {
    case "network":
      body = <NetworkCreate onClose={onClose} onCreated={onCreated} />;
      break;
    case "pool":
      body = <PoolCreate onClose={onClose} onCreated={onCreated} />;
      break;
    case "security-group":
      body = inSheet(
        t("vmBuilder.here.security-group"),
        <SgQuick
          open
          onOpenChange={open}
          onCreated={(name) => {
            onCreated(name);
            onClose();
          }}
        />,
      );
      break;
    case "image":
    case "iso":
      // 올리기는 진행 서랍을 보이므로 닫지 않는다(닫아도 올리기는 계속, 볼륨이 생기면 칸에 들어감).
      body = inSheet(
        t(labelKey(creating)),
        <ImageCard
          content={creating.kind === "iso" ? "iso" : "disk"}
          image={creating.kind === "image"}
          preferPool={
            creating.kind === "image"
              ? imageStore(pools, settings.data?.spec.images?.pool)?.pool.name
              : undefined
          }
          open
          onOpenChange={open}
          onCreated={onCreated}
        />,
      );
      break;
  }
  return <Suspense fallback={null}>{body}</Suspense>;
}
