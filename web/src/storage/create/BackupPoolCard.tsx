// 패널 안 빠른 카드(만들기 개편 설계 §6 막다른 길): 백업 풀이 없을 때 그 자리에서 디렉터리 백업 풀 하나를 만들고 바로 고른다 — 백업
// 저장소 작성기(CX-3)와 백업 일정·지금 백업(CX-6)이 함께 쓴다. 문구는 `storageCreate.*`(그 흐름 문구 묶음).
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { Input } from "@/components/ui/input";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";

/** 패널 안 빠른 카드: 디렉터리 백업 풀 하나(한 겹만 — 이 안에서 또 만들기는 없음) */
export function BackupPoolCard({ taken, onMade }: { taken: string[]; onMade(pool: string): void }) {
  const { t } = useTranslation();
  // 원격 범위(계획 90-4)의 지금 백업 카드 안에서도 그 클러스터에 만든다
  const api = useApi();
  return (
    <QuickCreate<{ name: string; path: string }>
      title={t("storageCreate.store.newPool")}
      openLabel={t("storageCreate.store.newPool")}
      defaultOpen
      initial={() => ({ name: uniqueName("backups", taken), path: "/var/lib/orbivisor/backups" })}
      fields={(f, set) => (
        <>
          <label className="flex flex-col gap-1 text-sm">
            {t("common.name")}
            <Input value={f.name} onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            {t("storageCreate.pools.path")}
            <Input value={f.path} onChange={(e) => set({ path: e.target.value })} />
          </label>
        </>
      )}
      problem={(f) => (f.path.startsWith("/") ? null : t("storageCreate.pools.errors.path"))}
      onCreate={async (f) => {
        await call(
          api.POST("/storage-pools", {
            body: {
              name: f.name,
              spec: { backend: { kind: "dir", path: f.path }, nodes: [], backups: true },
            },
          }),
        );
        toast.success(t("storageCreate.pools.created", { name: f.name }));
        onMade(f.name);
      }}
    />
  );
}
