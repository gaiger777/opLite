import { QueryClientProvider } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import { Outlet, useParams } from "react-router";

import { createApiClient, remoteApiPath, ScopeContext } from "@/api/client";
import { LiveProvider } from "@/api/LiveProvider";
import { createQueryClient } from "@/api/queryClient";
import { TaskIndexProvider } from "@/api/taskIndex";
import { usePermissions } from "@/auth/usePermissions";
import { VmActionHost } from "@/vms/VmActionHost";

/**
 * 원격 `remote`의 API 범위(계획 90-4 — 설계 §7.3): 안의 `useApi()`는 이 클러스터의 중계(`/api/v1/remotes/<원격>/api`)로 가는
 * 클라이언트, `useApiScope()`는 원격 이름이다(둘은 `api/client.ts`). 범위 밖은 전역 `api` 그대로다.
 */
export function ApiScopeProvider({ remote, children }: { remote: string; children: ReactNode }) {
  const value = useMemo(
    () => ({ remote, client: createApiClient(window.location.origin + remoteApiPath(remote)) }),
    [remote],
  );
  return <ScopeContext value={value}>{children}</ScopeContext>;
}

/**
 * 원격 들어가기 경로(`/fleet/c/:remote`)의 틀: 범위마다 따로인 캐시(`QueryClient` — 로컬 캐시와 섞이지 않는다), API 범위,
 * 중계 watch(`LiveProvider`), Task 색인·VM 동작 대화상자를 한 벌 더 둔다. 원격이 바뀌면 모두 새로다. 이 모듈들은 첫 화면
 * 묶음에 이미 있으므로 틀은 여기(첫 화면)에 두고, 원격 띠·링크 바꾸기는 늦게 받는 `fleet/RemoteScopeLayout`이다. 관리자가 아니면
 * 원격에 아무것도 묻지 않는다(화면을 볼 수 없다는 안내는 셸이 한다).
 */
export function RemoteScope() {
  const { remote = "" } = useParams();
  if (!usePermissions().has("cluster.admin")) {
    return null;
  }
  return <Scope key={remote} remote={remote} />;
}

function Scope({ remote }: { remote: string }) {
  const [queryClient] = useState(createQueryClient);
  return (
    <QueryClientProvider client={queryClient}>
      <ApiScopeProvider remote={remote}>
        <LiveProvider>
          <TaskIndexProvider>
            <VmActionHost>
              <Outlet />
            </VmActionHost>
          </TaskIndexProvider>
        </LiveProvider>
      </ApiScopeProvider>
    </QueryClientProvider>
  );
}
