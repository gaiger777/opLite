// 만들기 그릇 규칙(계획 85 틀 T3, 85-6): 칸 수로 그릇을 정한다 — A 대화상자(`FormDialog`)는 칸 4개 이하, 칸 5~12개나 구획
// 2~3개면 B 옆 서랍(`CreateSheet` — 단추 줄이 본문 밖에 붙어 칸을 덮지 않는다), 단계가 서로 기대면 C 단계 화면. 그릇 안에
// 고정 높이 스크롤 상자를 두지 않는다(본문 하나만 스크롤 — 사용자: "스크롤이 두 개"). 원본을 훑어 지킨다.
const sources = import.meta.glob<string>("/src/**/*.tsx", {
  query: "?raw",
  import: "default",
  eager: true,
});
const source = (file: string) => {
  const text = sources[file];
  if (text === undefined) {
    throw new Error(`no such file: ${file}`);
  }
  return text;
};

/** B 옆 서랍으로 옮긴 만들기·고치기(계획 85-6) */
const SHEETS: string[] = []; // 모두 작성기 서랍으로 옮김(만들기 개편 CX-6·CX-7 — 아래 `COMPOSERS`)
/** 고치기는 만들기와 같은 그릇 — 백업 저장소 설정(칸 7)도 서랍 */
const EDIT_SHEETS = ["/src/backupStores/StoreSheet.tsx"];

/** 칸 하나로 세는 것: `Field`, 체크, 칸을 그리는 부품 */
const FIELD = /<(?:Field|Checkbox|FolderSelect|FilePicker|[A-Z]\w*Fields?)\b/g;

/** 칸이 5개 이상이라 계획 85-8에서 B 옆 서랍으로 옮긴 대화상자(보내는 본문은 그대로 — 그릇만 바꿈) */
const SHEETS_858 = [
  // 템플릿 배포·이미지 받기는 작성기 서랍, VM 내보내기는 빠른 카드로 옮김(만들기 개편 CX-9)
  // 영역 만들기·고치기는 작성기 서랍으로 옮김(만들기 개편 CX-5 — `realms/create/realm.tsx`), 인증서도(CX-8 — `certs/create/cert.tsx`)
  "/src/storage/UploadDialog.tsx",
  "/src/numa/NodeTopologySection.tsx",
];
/** 85-8 서랍에서 작성기 서랍(`Composer`)으로 옮긴 만들기(만들기 개편 CX-4) */
const COMPOSERS = [
  "/src/networks/create/NetworkCreate.tsx",
  "/src/lb/create/LbCreate.tsx",
  "/src/routing/create/RouterCreate.tsx",
  // 배치 규칙 만들기·고치기(만들기 개편 CX-7)
  "/src/placement/create/PlacementCreate.tsx",
  // 경보 규칙·알림 대상 만들기·고치기(만들기 개편 CX-7 — 85-6 서랍에서)
  "/src/alerts/create/rule.tsx",
  "/src/alerts/create/target.tsx",
  // 인증서(CX-8)
  "/src/certs/create/cert.tsx",
  // 백업 일정·HA 그룹·HA 검사(85-6 서랍에서 — CX-6)
  "/src/backups/create/JobCreate.tsx",
  "/src/ha-groups/create/GroupCreate.tsx",
  "/src/ha-checks/create/CheckCreate.tsx",
  // DR 계획(화면)·Ceph 구성(화면)·SDN 설정(서랍) — CX-11
  "/src/dr/create/PlanCreate.tsx",
  "/src/ceph/create/CephSetup.tsx",
  "/src/sdn/create/SdnSetup.tsx",
  // 템플릿 배포·이미지 받기(CX-9 — 85-8 서랍에서)
  "/src/templates/create/DeployCreate.tsx",
  "/src/images/create/DownloadCreate.tsx",
  // 새 이전·대상 맞추기(CX-10 — 화면 마법사에서 작성기 화면으로)
  "/src/migrate/create/MigrationCreate.tsx",
  "/src/migrate/create/ImportTarget.tsx",
];

/** 칸이 5개 이상이라 옆 서랍인 것(계획 90-9 뒤 고침): 다른 클러스터로 옮기기 — 이 클러스터 안 옮기기는 대화상자 그대로 */
const SHEETS_909 = ["/src/fleet/FleetMoveForm.tsx"];

/**
 * 칸이 4개를 넘어도 대화상자로 두는 것(파일 → 원본의 칸 수 — 함께 보이지 않는 갈래 칸도 센다). 새로 더하지 않는다: 칸이 5개 이상인 새 폼은
 * `CreateSheet`로.
 * - 권한 주기(`PermissionsPanel`): 풀·네트워크·백업 저장소 서랍과 폴더·VM 권한 탭 안에서 연다 — 옆 서랍 위에 또 옆 서랍을 겹치면 보던
 *   서랍을 가린다. 함께 보이는 칸은 넷 이하다(대상 칸은 대상이 여럿일 때만, "아래에도" 체크는 개체 아닌 대상만, 사용자·그룹 칸은 갈래).
 */
const KEPT: Record<string, number> = {
  "/src/permissions/PermissionsPanel.tsx": 5,
};

it("uses the side sheet (not a dialog) for the forms moved in plans 85-6, 85-8 and 90-9", () => {
  for (const file of [...SHEETS, ...SHEETS_909]) {
    const text = source(file);
    expect(text, file).toMatch(/<CreateSheet\b/);
    expect(text, file).not.toMatch(/<FormDialog\b/);
  }
  for (const file of [...EDIT_SHEETS, ...SHEETS_858]) {
    expect(source(file), file).toMatch(/<CreateSheet\b/);
  }
  for (const file of SHEETS_858) {
    expect(source(file), file).not.toMatch(/<FormDialog\b/);
  }
  for (const file of COMPOSERS) {
    expect(source(file), file).toMatch(/<Composer\b/);
  }
  // 풀·백업 저장소 만들기(만들기 개편 CX-3): 작성기 서랍
  for (const file of [
    "/src/storage/create/PoolCreate.tsx",
    "/src/storage/create/StoreCreate.tsx",
  ]) {
    expect(source(file), file).toMatch(/as="sheet"/);
  }
});

it("keeps dialogs to four fields at most", () => {
  const over: string[] = [];
  let dialogs = 0;
  for (const [file, text] of Object.entries(sources)) {
    if (file.includes(".test.") || file === "/src/components/FormDialog.tsx") {
      continue;
    }
    for (const m of text.matchAll(/<FormDialog\b/g)) {
      dialogs += 1;
      const end = text.indexOf("</FormDialog>", m.index);
      const fields = (text.slice(m.index, end).match(FIELD) ?? []).length;
      if (fields > (KEPT[file] ?? 4)) {
        over.push(`${file}:${text.slice(0, m.index).split("\n").length} has ${fields} fields`);
      }
    }
  }
  expect(dialogs).toBeGreaterThan(40); // 만들기 개편 흐름이 대화상자를 빠른 카드로 옮기며 준다(CX-9: 49)
  expect(over).toEqual([]);
});

it("has no fixed-height scroll box inside the moved forms (one scrolling body)", () => {
  for (const file of [
    ...SHEETS,
    ...SHEETS_858,
    "/src/storage/create/PoolCreate.tsx",
    "/src/storage/create/StoreCreate.tsx",
    "/src/backups/create/JobCreate.tsx",
    "/src/ha-groups/create/GroupCreate.tsx",
    "/src/ha-checks/create/CheckCreate.tsx",
    ...SHEETS_909,
    "/src/dr/PlanEditor.tsx",
  ]) {
    const boxes = source(file).match(/\bmax-h-[^\s"'`]+/g) ?? [];
    expect(boxes, file).toEqual([]);
  }
});
