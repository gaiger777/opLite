import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { useList } from "@/api/live";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { compareVersions } from "@/lib/version";
import { formatBytes } from "@/lib/format";
import type { ReleaseNote } from "@/releases/notes";
import { ReleaseNotesButton, ReleaseSummary, useReleaseNotes } from "@/releases/ReleaseNotes";
import { Pill } from "@/settings/parts";
import { stateHint } from "@/stateHints/stateHint";
import { runUpload, sendFile } from "@/storage/upload";

type Schemas = components["schemas"];
export type Bundle = Schemas["UpdateBundleView"];
type BundleNode = Schemas["UpdateBundleNodeView"];

export const BUNDLES_KEY = ["update-bundles"] as const;
/** 함께 둘 수 있는 묶음 수(서버 `MAX_BUNDLES`) */
const MAX_BUNDLES = 3;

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

/** 노드들이 도는 판(위트니스 빼고, 낮은 판부터)과 그 판의 노드 이름 */
export function useRunningVersions(): { version: string; nodes: string[] }[] {
  const byVersion = new Map<string, string[]>();
  for (const n of useList("node").data ?? []) {
    if (n.spec.witness !== true && n.status.version) {
      byVersion.set(n.status.version, [...(byVersion.get(n.status.version) ?? []), n.name]);
    }
  }
  return [...byVersion]
    .map(([version, nodes]) => ({ version, nodes }))
    .sort((a, b) => compareVersions(a.version, b.version));
}

/** 묶음의 쓰임(계획 179): 도는 판, 되돌릴 바로 앞 판, 되돌릴 수 있는 더 앞 판. `floor`보다 낮은 판으로는 되돌리지 못한다. */
export function bundleUse(
  bundles: Bundle[],
  running: { version: string }[],
  floor: string,
): Map<string, "current" | "rollback" | "older"> {
  const newest = running.at(-1)?.version;
  const use = new Map<string, "current" | "rollback" | "older">();
  if (newest === undefined) return use;
  const older = bundles
    .filter((b) => compareVersions(b.version, newest) < 0 && compareVersions(b.version, floor) >= 0)
    .sort((a, b) => compareVersions(b.version, a.version));
  older.forEach((b, i) => use.set(b.id, i === 0 ? "rollback" : "older"));
  const current = bundles.find((b) => b.version === newest);
  if (current) use.set(current.id, "current");
  return use;
}

/**
 * 지금 판(노드마다 다르면 판마다의 노드)과 올린 묶음마다 판·크기·바뀐 점·쓰임("지금 판"·"롤백용"), 노드별 준비(실패한 까닭, 다시
 * 준비, 지우기). 앞 판이면 "이 판으로 되돌리기"(`onRollback`)가 있다.
 */
export function BundleList({
  write,
  onRollback,
}: {
  write: boolean;
  onRollback?: ((bundle: Bundle) => void) | undefined;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const bundles = useUpdateBundles();
  const [deleting, setDeleting] = useState<Bundle | null>(null);
  const [error, setError] = useState<string | null>(null);
  const items = bundles.data?.items ?? [];
  const running = useRunningVersions();
  const use = bundleUse(items, running, bundles.data?.rollback_floor ?? "");
  const notes = useReleaseNotes(items.map((b) => b.notes));
  const newest = running.at(-1)?.version;
  if (items.length === 0 && running.length === 0) {
    return null;
  }
  const canGoBack = [...use.values()].includes("rollback");
  // 자리가 다 찼으면 지울 것을 이름으로 알린다: 지금 판과 바로 앞 판이 아닌 가장 오래된 것
  const spare = items
    .filter((b) => use.get(b.id) !== "rollback" && use.get(b.id) !== "current")
    .sort((a, b) => compareVersions(a.version, b.version))[0];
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
      {running.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[13px]" data-testid="running-versions">
            {t("settingsUi.bundles.running")}{" "}
            {running.length === 1 ? (
              <span className="font-medium">{running[0]!.version}</span>
            ) : (
              running.map((r) => `${r.version} (${r.nodes.join(", ")})`).join(" · ")
            )}
          </p>
          {/* 지금 버전의 파일이 목록에 있으면 그 줄에 버튼이 있다. */}
          {newest !== undefined && ![...use.values()].includes("current") && (
            <ReleaseNotesButton version={newest} running={newest} notes={notes} />
          )}
        </div>
      )}
      {bundles.data && running.length > 0 && !canGoBack && (
        <p className="text-xs text-muted-foreground">{t("settingsUi.bundles.noRollback")}</p>
      )}
      {items.length >= MAX_BUNDLES && spare && (
        <p className="text-xs text-warning-fg">
          {t("settingsUi.bundles.full", { count: MAX_BUNDLES, version: spare.version })}
        </p>
      )}
      <ul className="flex flex-col gap-2" aria-label={t("settingsUi.bundles.title")}>
        {items.map((b) => (
          <li key={b.id} className="flex flex-col gap-2 rounded-lg px-3 py-2 ring-1 ring-border">
            <div className="flex flex-wrap items-center gap-2 text-[13px]">
              <span className="font-medium">Orbivisor {b.version}</span>
              {use.has(b.id) && (
                <Pill tone={use.get(b.id) === "current" ? "success" : "brand"}>
                  {t(
                    `settingsUi.bundles.use.${use.get(b.id) === "current" ? "current" : "rollback"}`,
                  )}
                </Pill>
              )}
              <span className="text-xs text-muted-foreground">
                {formatBytes(b.size)} · {new Date(b.uploaded_at * 1000).toLocaleString()}
              </span>
              <span className="flex-1" />
              <ReleaseNotesButton version={b.version} running={newest} notes={notes} />
              {write && b.nodes.some((n) => n.state === "failed" || n.state === "pending") && (
                <Button type="button" variant="outline" size="sm" onClick={() => void prepare(b)}>
                  {t("settingsUi.bundles.prepare")}
                </Button>
              )}
              {write && onRollback && ["rollback", "older"].includes(use.get(b.id) ?? "") && (
                <Button type="button" variant="outline" size="sm" onClick={() => onRollback(b)}>
                  {t("settingsUi.bundles.goBack")}
                </Button>
              )}
              {write && (
                <Button type="button" variant="outline" size="sm" onClick={() => setDeleting(b)}>
                  {t("common.delete")}
                </Button>
              )}
            </div>
            <BundleNotes bundle={b} notes={notes} />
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
          description={
            use.has(deleting.id) && use.get(deleting.id) !== "current"
              ? t("settingsUi.bundles.deleteRollbackText", { version: deleting.version })
              : t("settingsUi.bundles.deleteText")
          }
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

/** 한 문장 요약. 꼴이 다른 노트(직접 만든 파일)는 글 그대로. */
function BundleNotes({ bundle: b, notes }: { bundle: Bundle; notes: ReleaseNote[] }) {
  const note = notes.find((n) => n.version === b.version);
  if (note) {
    return <ReleaseSummary note={note} />;
  }
  return b.notes && <p className="text-xs whitespace-pre-line text-muted-foreground">{b.notes}</p>;
}

function NodeLine({ node: n }: { node: BundleNode }) {
  const { t } = useTranslation();
  return (
    <li className="flex flex-wrap items-start gap-2">
      <span className="font-medium">{n.name}</span>
      <StatusChip
        tone={NODE_TONE[n.state] ?? "neutral"}
        busy={n.state === "preparing"}
        hint={
          n.state === "failed"
            ? stateHint("settings.bundleFailed")
            : n.state === "pending" && stateHint("settings.bundlePending")
        }
      >
        {t(`settingsUi.bundles.state.${n.state}`, { defaultValue: n.state })}
      </StatusChip>
      {n.error && (
        <span className="min-w-0 flex-1 whitespace-pre-line text-destructive">{n.error}</span>
      )}
    </li>
  );
}
