# 증분 검토 재현 기록 · 8c7a58b3

[검토 요약](../../revision-8c7a58b3.md) · [실행 단위별 결과](tests.tsv) · [차이 대장](issues.tsv)

macOS arm64에서 `git archive`로 분리한 소스를 사용했다. 기준은 `8c7a58b30a59fe4f0708a382c959270fb7b4a520`이며 이전 비교 빌드는 직전 병합 `488de2aed`에서 만들었다. Rust 빌드와 웹 패키지는 로컬 캐시를 사용했다. 시험 서버나 운영 클러스터에 배포하지 않았다.

## 원본 시험

Cargo 1.100.0, Python 3.14.6, Node 24.12.0, pnpm 12.4.1이다. 아래 명령은 각각 별도 복사본의 루트에서 실행한다. Rust와 웹의 재실행 건수는 첫 실행 결과에 중복 합산하지 않았다.

```bash
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUST_TEST_THREADS=3
pkgs="-p orbivisor-api -p orbivisor-types -p orbivisorctl -p orbivisor-driver -p orbivisor-store -p orbivisor-reconciler -p orbivisor-cluster -p orbivisord --features orbivisord/upgrade-it"
cargo test --locked --offline -j2 --no-fail-fast $pkgs --lib --bin orbivisorctl --bin orbivisord --test acme_api --test alerts --test backup_store_recover --test backup_tasks --test buckets --test ca_requests --test ceph --test ceph_tasks --test declarative --test declarative_kinds_a --test declarative_kinds_b --test drain --test fleet --test fleet_incoming --test fleet_migrate --test fleet_move --test fleet_tunnel --test guest_patches --test lb_tls --test node_power --test openapi --test os_patches --test permissions --test remotes --test settings --test shares --test two_nodes --test vip
```

Rust의 기본 제외 10건은 다음과 같다. Linux에서만 동작하는 공유 저장소 경로는 실제 장비로 확인해야 한다.

- `inventory::tests::scale_counts_contents_search`
- `simulate::tests::simulate_large_failures`
- `simulate_api::tests::simulate_large_add_vms`
- `fleet_scale_64_by_64_by_5000`
- `the_same_shared_vg_hands_over_activation_without_copying`
- `the_shared_storage_mode_never_deletes_the_image`
- `folders::tests::quota_apply_cost_with_10k_vms`
- `metering::tests::full_scale_ledger_size`
- `state_machine::tests::history_overhead`
- `metrics::sampler::tests::tick_time_with_the_meter`

웹 원본 시험 목록은 `tests.tsv`의 ‘웹 회귀’ 64개 파일과 ‘웹 추가 회귀’ 28개 파일이다. 원본끼리 중복되지 않는다. 일부 화면이 모의 응답이 없는 경로를 호출해 MSW 경고가 남았다. 예를 들어 `notification-targets`와 `dr-plans`의 응답 자체를 검증한 것으로 해석하면 안 된다.

```bash
cd web
pnpm install --offline --frozen-lockfile
pnpm typecheck
for group in '웹 회귀' '웹 추가 회귀'
do
  files=$(awk -F '\t' -v group="$group" '$2==group {sub("^web/","",$3); print $3}' "$REVIEW_DIR/tests.tsv")
  node node_modules/vitest/vitest.mjs run --maxWorkers=1 --testTimeout=60000 --reporter=verbose $files
done
```

`REVIEW_DIR`은 이 검토 디렉터리의 절대 경로다. macOS에서 Rust 링크 시 `__eh_frame` 크기 경고가 있었고 실행 파일은 생성됐다.

## Q-2074

`orbivisor-types`의 관련 세 시험만 같은 시험 바이너리에서 다시 실행했다. `port`는 정수 443으로 직렬화된다. 기본값이 입력에서 생략되는 경우와 출력에서도 생략해야 하는지를 구분해야 한다.

| 시험 | 단언 | 결과 |
|---|---|---|
| `s3.rs::s3_storage_format_is_stable` | 호스트와 포트 443 | 통과 |
| `ceph.rs:1672` · `a_ceph_without_s3_is_unchanged` | S3가 있는 분기에서 호스트만 | 실패 |
| `task.rs:2341` · `ceph_ops_are_tagged_by_kind` | `ceph-s3-enable`의 s3 객체에 호스트만 | 실패 |

```bash
cargo test --locked --offline -p orbivisor-types --lib -- a_ceph_without_s3_is_unchanged ceph_ops_are_tagged_by_kind s3_storage_format_is_stable
```

## Q-2076

`web/src/dashboard/Home.test.tsx:495`에서 Recent tasks를 선택했다는 안내를 기대했으나 Alerts가 Nodes overview 앞으로 이동했다는 문구가 남았다. 알림 위젯을 위로 옮기고 바로 최근 작업 손잡이에 초점을 둔 뒤 Space를 누르는 순서다.

| 실행 | 관찰 |
|---|---|
| 현재 빌드, 추가 파일 28개 및 Home 파일 단독 | 양쪽에서 같은 문구 실패. Home 파일 단독은 18건 통과, 1건 실패 |
| 현재 빌드, 대상 사례만 두 번 | 모두 통과 |
| 현재 빌드, 직전 편집 사례와 함께 세 번 | 첫 실행에서 안내 문구 실패, 이후 두 번 통과 |
| 이전 빌드, Home 파일 전체 | 19건 통과 |
| 이전 빌드, 같은 두 사례 두 번 | 안내 시험은 모두 통과. 첫 실행에서 앞 사례의 node-a 조회가 한 번 실패 |
| 임시 사본에서 최근 작업 손잡이를 찾기 직전에 한 프레임 대기 | 두 사례 모두 두 번 통과. 원본도 결과가 달라져 이 실험만으로는 원인을 특정할 수 없다 |

`EditMode.tsx::focusLater`의 다음 프레임 초점 복귀와 키 입력의 순서를 실브라우저에서 확인할 필요가 있다. 임시 대기문은 `await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));`이다.

```bash
node node_modules/vitest/vitest.mjs run --maxWorkers=1 --testTimeout=60000 src/dashboard/Home.test.tsx -t 'edits the home in place|reorders with the up'
```

## 웹 모의 확인

아래 블록을 각각 격리된 web 복사본의 해당 시험 파일 끝에 붙여 기존 fixture와 함께 실행한다. 앞 두 파일은 함께 실행했고 세 번째 파일은 따로 실행했다. 모의 시험에서는 관찰한 동작을 단언한다. 통과는 그 현상을 확인했다는 뜻이다.

```bash
node node_modules/vitest/vitest.mjs run --maxWorkers=1 --testTimeout=60000 src/guide/Manual.test.tsx src/buckets/buckets.test.tsx -t 'increment '
node node_modules/vitest/vitest.mjs run --maxWorkers=1 --testTimeout=60000 src/fleet/FleetMoveForm.test.tsx -t 'increment '
```

### web/src/guide/Manual.test.tsx

Q-2055·2056. 조회자 검색에서 보이는 말과 검색되는 말을 비교했다. 빈 인벤토리의 관리자 목차도 확인했다. 왼쪽 메뉴와의 차이는 nav.ts의 조건을 함께 대조했다.

```tsx
it("increment viewer manual search and visibility", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { as: { ...ADMIN, role: "viewer" }, path: "/volumes" });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  const article = await screen.findByRole("article");
  expect(article.textContent).toContain("pool usage");
  expect(article.textContent).not.toContain("Deleting a volume");
  const search = screen.getByRole("searchbox", { name: "Search the help" });
  const hasVolumes = () => within(contents()).queryByRole("button", { name: /volumes/i });
  expect(hasVolumes()).not.toBeNull();
  await user.type(search, "pool usage");
  expect(hasVolumes()).toBeNull();
  await user.clear(search);
  await user.type(search, "Deleting a volume");
  expect(hasVolumes()).not.toBeNull();
});
it("increment empty inventory manual", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article");
  expect(within(contents()).getByRole("button", { name: "Kubernetes" })).toBeInTheDocument();
  expect(within(contents()).getByRole("button", { name: "Usage" })).toBeInTheDocument();
});
```

### web/src/buckets/buckets.test.tsx

Q-2057~2059, Q-2063, Q-2073. 인증서 목록과 복제 본문, 객체 한도만 있는 경우와 용량 한도가 있는 대조군, 193자 이름과 포트 경계, 예시 문자열을 확인했다. 인증서를 발급하거나 업로드 명령을 실행하지 않았다.

```tsx
it("increment S3 and load balancer certificates in the gateway picker", async () => {
  const user=userEvent.setup();
  serve([]);
  const items=["s3","load_balancer"].map((install,i)=>({
    id:`019a0f3c-0000-7000-8000-00000000000${i}`, revision:1,name:install+"-example",
    labels:{},spec:{install,names:["s3.example.com"]},status:{}
  }));
  server.use(
    http.get(apiUrl("/tls-certificates"),()=>HttpResponse.json({revision:1,items:[]})),
    http.get(apiUrl("/certificates"),()=>HttpResponse.json({revision:1,items})),
  );
  renderPage(<S3Section admin/>,{path:"/ceph"});
  await user.click(await screen.findByRole("button",{name:"Edit"},{timeout:5000}));
  const dialog=await screen.findByRole("dialog");
  expect(await within(dialog).findByRole("option",{name:/load_balancer-example/})).toBeInTheDocument();
  expect(within(dialog).queryByRole("option",{name:/s3-example/})).toBeNull();
});
it.each([true,false])("increment object limit in bucket detail with size limit %s",async(hasSize)=>{
  const b=bucket("logs",{quota_objects:90,...(hasSize?{quota_bytes:GIB}:{})},{used_bytes:100,objects:40});
  serve([b]); show(b);
  await screen.findByRole("button",{name:"Edit"},{timeout:5000});
  expect(document.body.textContent?.includes("40 / 90")).toBe(hasSize);
  expect(document.body.textContent?.includes("(no limit)")).toBe(!hasSize);
});
it("increment preliminary gateway port and name checks",()=>{
  const host=["a".repeat(60),"b".repeat(60),"c".repeat(60),"example","com"].join(".");
  const fields={host,port:"8006",certificate:"",nodes:[],addresses:"10.0.0.5/24"};
  expect(host.length).toBeGreaterThan(189);
  expect(s3Errors(fields).host).toBeUndefined();
  expect(s3Errors(fields).port).toBeUndefined();
  expect(s3Errors({...fields,port:"65536"}).port).toBeDefined();
});

it("increment ACME copy of S3 installation", async () => {
  const { similarCert, certRequest } = await import("@/certs/create/cert");
  const s3 = {name:"gateway",spec:{install:"s3",names:["s3.example.com"],
    account:"test",scope:{kind:"shared"},challenge:{kind:"http01"}}};
  const form=similarCert(s3 as Parameters<typeof similarCert>[0],[]);
  expect(form.install).toBe("api");
  expect(certRequest(form)).not.toHaveProperty("install");
  const control=similarCert({...s3,spec:{...s3.spec,install:"load_balancer"}} as Parameters<typeof similarCert>[0],[]);
  expect(certRequest(control).install).toBe("load_balancer");
});
it("increment examples for a key allowed to list", () => {
  const example={access_key:"example",secret_key:"placeholder"};
  expect(snippet("aws","logs",CONNECTION,example,true)).toContain("s3 cp file.txt");
  expect(snippet("rclone","logs",CONNECTION,example,true)).toContain("copy ./data");
});
```

### web/src/fleet/FleetMoveForm.test.tsx

Q-2075. 관리자 전용 조회는 API 시험 hub_endpoints_need_an_admin_every_node_and_a_remote_limit에서 확인했다. 웹에는 위임 사용자의 권한과 목록 요청의 403을 모의해 대화상자와 선택지를 검사했다.

```tsx
it("increment delegated VM move when hub listing is unavailable", async () => {
  mockLists({vm:[web], node:NODES, volume:VOLUMES, "storage-pool":[pool("local"),pool("nfs")]});
  const root=["system.read","cluster.read","vm.migrate","vm.fleet_move"];
  let queries=0;
  server.use(
    http.get(apiUrl("/permissions/mine"),()=>HttpResponse.json({
      all:false, root, root_contents:root, folders:{},contents:{},objects:[]
    })),
    http.get(apiUrl("/fleet"),()=>{
      queries++;
      return HttpResponse.json({code:"forbidden",message:"admin required"},{status:403});
    })
  );
  renderPage(<VmMigrateDialog vm={web} onClose={()=>{}}/>, {as:OPERATOR});
  await userEvent.click(await screen.findByRole("radio",{name:"Remote cluster"}));
  await waitFor(()=>expect(queries).toBeGreaterThan(0));
  const dialog=await screen.findByRole("dialog",{name:"Migrate web"});
  expect(await within(dialog).findByRole("alert")).toBeVisible();
  expect(dialog.querySelectorAll('option[value="b"]')).toHaveLength(0);
  expect(dialog.querySelectorAll('select option[value]:not([disabled])')).toHaveLength(0);
});
```


## 이전 빌드와 혼합 버전

이전 빌드와 현재 빌드에 서로 다른 `CARGO_TARGET_DIR`을 썼다. 이전 빌드의 `orbivisord`를 담은 디렉터리를 지정한다. `qemu-img` 등 로컬 시험 의존성이 필요하다.

```bash
# 488de2aed의 별도 복사본
CARGO_TARGET_DIR="$OLD_TARGET" cargo build --locked --offline -j2 -p orbivisord --bin orbivisord
# 8c7a58b3의 별도 복사본
ORBIVISOR_UPGRADE_FROM="$OLD_TARGET/debug" cargo test --locked --offline -j2 -p orbivisord --features upgrade-it --test upgrade -- --nocapture --test-threads=1
```

이전 빌드의 롤링 업그레이드와 더 새 빌드의 데이터 디렉터리 거절이 통과했다. 새 기능 목록은 `ceph-s3`·`s3-buckets`였고 혼합 중 각 생성 요청의 `cluster_upgrading` 검사를 통과했다. 실제 Ceph에 게이트웨이와 버킷을 설치하는 시험은 포함하지 않는다.

## 문서와 계약

전체 계약을 다시 뽑고 이 검토의 `openspec` 디렉터리에서 일치 여부를 검사했다. 702개 OpenAPI 경로·메서드가 정적 추출과 일치한다. 원격 중계·SCIM의 포괄 경로 등 10개는 경로표에만 있다.

```bash
cargo build --locked --offline -p orbivisor-api -p orbivisorctl --bin orbivisor-api-openapi --bin orbivisorctl
"$CARGO_TARGET_DIR/debug/orbivisor-api-openapi" > "$CHECK_DIR/openapi.json"
python3 openspec/tools/extract_contracts.py --ctl "$CARGO_TARGET_DIR/debug/orbivisorctl" --openapi "$CHECK_DIR/openapi.json" --check
python3 openspec/tools/check.py
OPENSPEC_TELEMETRY=0 openspec validate --all --strict
git diff --check
```

`CARGO_TARGET_DIR` 및 `OLD_TARGET`은 서로 다른 빌드 경로, `CHECK_DIR`은 임시 결과 디렉터리다. 제품 소스의 미커밋 변경 없이 실행했다.
