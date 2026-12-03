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
const SHEETS = [
  "/src/storage/PoolsPage.tsx",
  "/src/backups/BackupJobsPage.tsx",
  "/src/alerts/RuleForm.tsx",
  "/src/ha-groups/HaGroupsPage.tsx",
  "/src/ha-checks/HaChecksPage.tsx",
  "/src/placement/PlacementRulesPage.tsx",
  "/src/alerts/NotificationTargetsPage.tsx",
];
/** 고치기는 만들기와 같은 그릇 — 백업 저장소 설정(칸 7)도 서랍 */
const EDIT_SHEETS = ["/src/backupStores/StoreSheet.tsx"];

/** 칸 하나로 세는 것: `Field`, 체크, 칸을 그리는 부품 */
const FIELD = /<(?:Field|Checkbox|FolderSelect|FilePicker|[A-Z]\w*Fields?)\b/g;

/**
 * 칸이 4개를 넘는 대화상자 가운데 아직 옮기지 않은 것(파일 → 원본의 칸 수 — 함께 보이지 않는 갈래 칸도 센다). 85-6 범위 밖 — 계획 85-8(마무리)에서 B 서랍이나 단계로
 * 옮긴다. 새로 더하지 않는다: 칸이 5개 이상인 새 폼은 `CreateSheet`로.
 */
const LATER: Record<string, number> = {
  "/src/templates/DeployDialog.tsx": 12,
  "/src/images/ImageDownloadDialog.tsx": 11,
  "/src/realms/RealmsPage.tsx": 10,
  "/src/networks/NetworksPage.tsx": 9,
  "/src/lb/LoadBalancersPage.tsx": 8,
  "/src/certs/dialogs.tsx": 8,
  "/src/storage/UploadDialog.tsx": 6,
  "/src/isos/DownloadDialog.tsx": 6,
  "/src/routing/RoutersPage.tsx": 5,
  "/src/permissions/PermissionsPanel.tsx": 5,
  "/src/numa/NodeTopologySection.tsx": 5,
  "/src/exports/ExportDialog.tsx": 5,
};

it("uses the side sheet (not a dialog) for the forms moved in plan 85-6", () => {
  for (const file of SHEETS) {
    const text = source(file);
    expect(text, file).toMatch(/<CreateSheet\b/);
    expect(text, file).not.toMatch(/<FormDialog\b/);
  }
  for (const file of EDIT_SHEETS) {
    expect(source(file), file).toMatch(/<CreateSheet\b/);
  }
  // 백업 저장소 만들기: 단계 셋이 같은 서랍의 구획들(+ 백업 잠금, 복구 키도 같은 서랍) — 서랍 틀은 `CreateSheet`와 같다
  const wizard = source("/src/backupStores/StoreWizard.tsx");
  expect(wizard).toMatch(/data-slot="create-sheet"/);
  expect(wizard).toMatch(/data-slot="create-sheet-footer"/);
  expect(wizard.match(/<FormSection\b/g)?.length).toBeGreaterThanOrEqual(3);
  // DR 새 계획은 단계 화면(위 단계 줄 + 오른쪽 요약 + 아래 뒤로·다음)
  const plan = source("/src/dr/PlanPage.tsx");
  expect(plan).toMatch(/<WizardSteps\b/);
  expect(plan).toMatch(/<WizardActions\b/);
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
      if (fields > (LATER[file] ?? 4)) {
        over.push(`${file}:${text.slice(0, m.index).split("\n").length} has ${fields} fields`);
      }
    }
  }
  expect(dialogs).toBeGreaterThan(60);
  expect(over).toEqual([]);
});

it("has no fixed-height scroll box inside the moved forms (one scrolling body)", () => {
  for (const file of [...SHEETS, "/src/backupStores/StoreWizard.tsx", "/src/dr/PlanEditor.tsx"]) {
    const boxes = source(file).match(/\bmax-h-[^\s"'`]+/g) ?? [];
    expect(boxes, file).toEqual([]);
  }
});
