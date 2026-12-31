import { useQuery } from "@tanstack/react-query";
import { Check, ChevronsUpDown } from "lucide-react";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMatch, useNavigate } from "react-router";

import { api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Kbd } from "@/components/ui/kbd";
import { createItems } from "@/layout/create";
import { keyLabel } from "@/lib/shortcuts";
import { useRemotes } from "@/remotes/remotes";

/** 머리줄의 검색 상자 모양 단추. 팔레트를 연다(⌘K). */
export function SearchButton({ onOpen }: { onOpen(): void }) {
  const { t } = useTranslation();
  const Icon = ACTION_ICONS.search;
  return (
    <Button
      variant="outline"
      onClick={onOpen}
      aria-label={t("palette.open")}
      aria-keyshortcuts="Meta+K Control+K"
      className="text-muted-foreground lg:w-64 lg:justify-start"
    >
      <Icon />
      <span className="hidden lg:inline">{t("palette.placeholder")}</span>
      <Kbd className="ml-auto hidden lg:inline-flex">{keyLabel("mod+k")}</Kbd>
    </Button>
  );
}

const Launcher = lazy(() => import("@/composer/load").then((m) => m.loadLauncher()));

/**
 * "+"(만들기) 단추. 누르거나 `c`(`open`)를 누르면 만들기 판(`composer/Launcher` — 처음 열 때 받는 늦은 조각)이 열린다. 첫 화면
 * 묶음에는 단추와 `import()`만 든다(`composer/bundle.test.ts`). 만들 수 있는 것이 하나도 없으면(viewer) 단추가 없다.
 * 원격 들어가기(`/fleet/c/<원격>/…` — 계획 90-4) 안에서도 없다: 판의 흐름은 모두 이 클러스터의 화면·API라 원격을 보며 누르면 이
 * 클러스터에 만들어진다. 원격 위 만들기는 그 범위 화면의 단추(중계 `useApi()`)가 한다.
 */
export function CreateMenu({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange(v: boolean): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const anchor = useRef<HTMLButtonElement>(null);
  const [wanted, setWanted] = useState(false);
  const remote = useMatch("/fleet/c/:remote/*") !== null;
  if (open && !wanted && !remote) {
    setWanted(true);
  }
  // 범위 안에서 누른 `c`가 범위를 떠날 때 판을 열지 않게
  useEffect(() => {
    if (remote && open) {
      onOpenChange(false);
    }
  }, [remote, open, onOpenChange]);
  if (remote || createItems(perms).length === 0) {
    return null;
  }
  const Icon = ACTION_ICONS.create;
  return (
    <>
      {/* 중립 아이콘 단추(계획 85 진단 C8): 브랜드 파랑은 화면의 주 동작 하나에만 쓴다 */}
      <Button
        ref={anchor}
        variant="outline"
        size="icon"
        aria-label={t("create.menu")}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-keyshortcuts="C"
        title={t("common.create")}
        onClick={() => onOpenChange(!open)}
      >
        <Icon />
      </Button>
      {wanted && (
        <Suspense fallback={null}>
          <Launcher open={open} onOpenChange={onOpenChange} anchor={anchor} />
        </Suspense>
      )}
    </>
  );
}

/**
 * 클러스터 전환: 이 클러스터와 원격 클러스터들. 원격을 고르면 그 클러스터의 VM 보기(`/remotes/:name`)로 간다.
 * 원격 목록은 메뉴를 열 때만 읽는다.
 */
export function ClusterSwitch() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const [open, setOpen] = useState(false);
  // 클러스터 이름은 루트 `cluster.read`가 있어야 읽는다(폴더 사용자에게는 전환을 두지 않는다).
  const clusterRead = perms.has("cluster.read");
  const cluster = useQuery({
    queryKey: ["cluster"],
    queryFn: () => call(api.GET("/cluster")),
    enabled: clusterRead,
  });
  // 원격 화면은 이 클러스터의 관리자만 연다(0.1.62)
  const readRemotes = perms.can("write", "remote");
  const remotes = useRemotes(open && readRemotes);
  const name = cluster.data?.name ?? "";
  if (!clusterRead) {
    return null;
  }
  return (
    <DropdownMenu open={open} onOpenChange={setOpen}>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          className="hidden max-w-48 lg:inline-flex"
          aria-label={t("cluster.switch", { name })}
        >
          <span className="truncate">{name}</span>
          <ChevronsUpDown className="opacity-60" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-56">
        <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
          {t("cluster.thisCluster")}
        </DropdownMenuLabel>
        <DropdownMenuItem onSelect={() => void navigate("/")}>
          <Check />
          <span className="truncate">{name}</span>
        </DropdownMenuItem>
        {readRemotes && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
              {t("nav.remotes")}
            </DropdownMenuLabel>
            {remotes.isPending && (
              <DropdownMenuItem disabled>{t("common.loading")}</DropdownMenuItem>
            )}
            {remotes.data?.length === 0 && (
              <DropdownMenuItem disabled>{t("cluster.noRemotes")}</DropdownMenuItem>
            )}
            {remotes.data?.map((remote) => (
              <DropdownMenuItem
                key={remote.name}
                onSelect={() => void navigate(`/remotes/${encodeURIComponent(remote.name)}`)}
              >
                <span className="size-4" aria-hidden />
                <span className="truncate">{remote.name}</span>
              </DropdownMenuItem>
            ))}
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
