import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { runUpload, sendFile } from "@/storage/upload";

type Schemas = components["schemas"];
type Bundle = Schemas["UpdateBundleView"];
type BundleNode = Schemas["UpdateBundleNodeView"];

const BUNDLES_KEY = ["update-bundles"] as const;

const NODE_TONE: Record<string, StatusTone> = {
  ready: "success",
  preparing: "info",
  failed: "danger",
  pending: "neutral",
};

/** 올린 업데이트 묶음(계획 152). 준비 Task가 바뀌면 다시 읽는다(`live.ts`). */
export function useUpdateBundles() {
  const api = useApi();
  return useQuery({
    queryKey: BUNDLES_KEY,
    queryFn: () => call(api.GET("/update-bundles")),
    staleTime: Infinity,
  });
}

function isBundle(body: unknown): body is Bundle {
  return typeof (body as Partial<Bundle> | null)?.version === "string";
}

/** 카드 제목 줄의 "업데이트 파일 올리기": 고르면 바로 올리고 진행률을 알림으로 보인다. 확인 키가 없는 노드면 못 누른다. */
export function UploadBundleButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const input = useRef<HTMLInputElement>(null);
  const bundles = useUpdateBundles();
  const noKey = bundles.data?.key === false;

  function upload(file: File) {
    runUpload(
      file,
      {
        name: file.name,
        check: async () => {},
        send: (options) =>
          sendFile("/update-bundles", new URLSearchParams(), file, 201, isBundle, options),
        done: (bundle, id) => {
          toast.success(t("settingsUi.bundles.uploaded", { version: bundle.version }), {
            id,
            action: undefined,
            duration: 6000,
          });
          void queryClient.invalidateQueries({ queryKey: BUNDLES_KEY });
        },
        noResponse: t("settingsUi.bundles.noResponse"),
      },
      t,
    );
  }

  return (
    <>
      <input
        ref={input}
        type="file"
        accept=".orbu"
        className="hidden"
        aria-label={t("settingsUi.bundles.file")}
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) {
            upload(file);
          }
        }}
      />
      <Button
        type="button"
        size="sm"
        disabled={!bundles.data || noKey}
        title={noKey ? t("settingsUi.bundles.noKey") : undefined}
        onClick={() => input.current?.click()}
      >
        {t("settingsUi.bundles.upload")}
      </Button>
    </>
  );
}

/** 올린 묶음마다 판·크기·바뀐 점과 노드별 준비(실패한 까닭, 다시 준비, 지우기). 없으면 아무것도 보이지 않는다. */
export function BundleList({ write }: { write: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const bundles = useUpdateBundles();
  const [deleting, setDeleting] = useState<Bundle | null>(null);
  const [error, setError] = useState<string | null>(null);
  const items = bundles.data?.items ?? [];
  if (items.length === 0) {
    return null;
  }
  const refresh = () => queryClient.invalidateQueries({ queryKey: BUNDLES_KEY });
  const path = (b: Bundle) => ({ params: { path: { key: b.id } } });

  async function prepare(b: Bundle) {
    setError(null);
    try {
      await call(api.POST("/update-bundles/{key}/actions/prepare", path(b)));
      await refresh();
    } catch (err) {
      setError(errorMessage(t, err));
    }
  }

  return (
    <div className="flex flex-col gap-2 border-b px-4 py-3.5 sm:px-[18px]">
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <ul className="flex flex-col gap-2" aria-label={t("settingsUi.bundles.title")}>
        {items.map((b) => (
          <li key={b.id} className="flex flex-col gap-2 rounded-lg px-3 py-2 ring-1 ring-border">
            <div className="flex flex-wrap items-center gap-2 text-[13px]">
              <span className="font-medium">Orbivisor {b.version}</span>
              <span className="text-xs text-muted-foreground">
                {formatBytes(b.size)} · {new Date(b.uploaded_at * 1000).toLocaleString()}
              </span>
              <span className="flex-1" />
              {write && b.nodes.some((n) => n.state === "failed" || n.state === "pending") && (
                <Button type="button" variant="outline" size="sm" onClick={() => void prepare(b)}>
                  {t("settingsUi.bundles.prepare")}
                </Button>
              )}
              {write && (
                <Button type="button" variant="outline" size="sm" onClick={() => setDeleting(b)}>
                  {t("common.delete")}
                </Button>
              )}
            </div>
            {b.notes && (
              <p className="text-xs whitespace-pre-line text-muted-foreground">{b.notes}</p>
            )}
            <ul className="flex flex-col gap-1 text-xs">
              {b.nodes.map((n) => (
                <NodeLine key={n.node} node={n} />
              ))}
            </ul>
          </li>
        ))}
      </ul>
      {deleting && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setDeleting(null)}
          title={t("settingsUi.bundles.deleteTitle", { version: deleting.version })}
          description={t("settingsUi.bundles.deleteText")}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            await call(api.DELETE("/update-bundles/{key}", path(deleting)));
            await refresh();
          }}
        />
      )}
    </div>
  );
}

function NodeLine({ node: n }: { node: BundleNode }) {
  const { t } = useTranslation();
  return (
    <li className="flex flex-wrap items-start gap-2">
      <span className="font-medium">{n.name}</span>
      <StatusChip tone={NODE_TONE[n.state] ?? "neutral"} busy={n.state === "preparing"}>
        {t(`settingsUi.bundles.state.${n.state}`, { defaultValue: n.state })}
      </StatusChip>
      {n.error && (
        <span className="min-w-0 flex-1 whitespace-pre-line text-destructive">{n.error}</span>
      )}
    </li>
  );
}
