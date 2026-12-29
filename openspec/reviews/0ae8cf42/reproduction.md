# 격리 시험과 재현 조건

[증분 검토](../../revision-0ae8cf42.md) · [상태 대조](issues.tsv) · [시험 집계](tests.tsv)

2026년 12월 29일 macOS arm64에서 제품 기준 `0ae8cf42`와 앞 판 `93aabc94`를 각각 `git archive`로 풀어 실행했다. 실제 클러스터 설정과 제품 저장소의 시험 코드는 변경하지 않았다. 추가 시험의 통과는 작성한 관찰값과 일치했다는 뜻이다. 오류가 발생해야 통과하는 단언도 포함한다.

## 저장소 시험

아래 명령은 저장소 루트에서 시작한다. Cargo와 pnpm의 잠긴 의존성이 로컬 캐시에 있어야 한다. `qemu-img`와 `qemu-nbd`는 로컬 QEMU 11.1.3을 이용했다. 테스트 실행 파일은 데몬과 같은 트리에서 빌드한다. 공통 환경 변수는 각 셸에도 적용한다.

```bash
set -e
work=$(mktemp -d)
mkdir "$work/old" "$work/current"
git archive 93aabc94 | tar -xf - -C "$work/old"
git archive 0ae8cf42 | tar -xf - -C "$work/current"
export CARGO_TARGET_DIR="$work/target"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
bash packaging/tests/name-test.sh
(cd "$work/old" && CARGO_TARGET_DIR="$work/old-target" cargo build --locked --offline -j5 -p orbivisord -p orbivisorctl --bin orbivisord --bin orbivisorctl)
cd "$work/current"
cargo build --locked --offline -j5 -p orbivisorctl -p orbivisor-api --bin orbivisorctl --bin orbivisor-api-openapi
(cd web && pnpm install --offline --frozen-lockfile && pnpm typecheck && pnpm test --maxWorkers=4)
bash packaging/tests/build-deb-test.sh
api=()
for name in alerts containers cpu_models drain gpu_api ha incoming lb_autoscale metrics migrate placement prometheus rehearsals snapshot_tasks two_nodes usb
do
  api+=(--test "$name")
done
cargo test --locked --offline -j5 --no-fail-fast -p orbivisor-api "${api[@]}"
libs=(-p orbivisor-api -p orbivisor-driver -p orbivisor-cluster -p orbivisor-peer -p orbivisor-qemu -p orbivisor-types -p orbivisorctl -p orbivisor-reconciler)
cargo test --locked --offline -j5 --no-fail-fast --lib "${libs[@]}"
cargo test --locked --offline -j5 -p orbivisord --bin orbivisord
cargo test --locked --offline -j5 -p orbivisor-peer --test grpc
cargo test --locked --offline -j5 -p orbivisor-reconciler --test firmware --test ha --test hotplug --test migration --test reconcile
```

`name-test.sh`는 Git 추적 파일을 검사하므로 압축을 푼 디렉터리에서는 `git grep`으로 검사를 시작하지 못한다. 작업 트리에서 다시 실행했다. `build-deb-test.sh`는 도구를 대체하는 패키징 시험이다.

- `containers`에서 `a_backup_comes_back_as_a_container`, `a_guest_root_is_personalised_by_the_helper`, `a_node_without_helpers_says_so_before_copying`이 볼륨을 읽지 못했다. `TMPDIR=/tmp`로도 동일했다. `qemu-nbd`를 실행 경로에 추가하니 현재와 이전 판 모두 각 판의 같은 시험 실행 파일에서 30건씩 통과했다.
- `orbivisor-driver`의 `hostcheck::tests::ping_runs_the_configured_binary`에서 모의 명령 `ping-silent`가 기대한 종료 상태 1 대신 3초 시간 초과로 관찰됐다. 같은 실행 파일을 `--test-threads=3`으로 재실행해 854건 모두 통과했다. QEMU 경로도 추가한 상태였으며 최초 시간 초과 원인은 확정하지 못했다.
- Rust 연결 단계에서 큰 `__eh_frame`에 관한 링커 경고가 있었다. `openspec/tools/check.py`의 경고 집계와 구별한다. `tests.tsv`의 ‘Rust’만 최종 집계하며 ‘진단’과 ‘Rust 첫 실행’은 더하지 않는다.

## 순차 업그레이드

```bash
cd "$work/current"
ORBIVISOR_UPGRADE_FROM="$work/old-target/debug" cargo test --locked --offline -j5 --no-fail-fast -p orbivisord --features upgrade-it --test upgrade -- --nocapture --test-threads=1
```

`Q-1991`의 첫 실행은 QEMU 실행 경로가 빠진 상태에서 `crates/orbivisord/tests/upgrade.rs:749`의 16 MiB 볼륨 생성에 실패했다. QEMU 경로를 지정한 뒤 앞 판 노드 셋과 시험 데이터를 준비했다. `rolling_upgrade_from_the_previous_build`가 같은 파일 811행에서 `MIXED_CHECKED`에 없는 `usb-redirect`와 `memory-reclaim`을 보고해 중단됐다. 두 시험 중 하나가 통과하고 하나가 실패했다. 실제 교체와 교체 후 읽기·쓰기는 검증하지 못했다. [이전 기준](../93aabc94/reproduction.md)은 출발 판이 달라 다섯 기능이 빠졌던 기록이다.

## 추가 시험

아래 코드 블록은 임시 시험 트리에서만 사용한다. 저장소에 있는 시험을 모두 실행한 뒤 추가하면 원래 집계와 분리된다. 웹 의존성을 설치한 같은 버전의 별도 사본에서도 실행할 수 있다.

### 경보 규칙

`crates/orbivisor-api/tests/alerts.rs`를 같은 디렉터리의 `review_rules.rs`로 복사하고 아래 블록을 덧붙인다. `cargo test --locked --offline -p orbivisor-api --test review_rules -- --nocapture --test-threads=1 review_mixed_rules incremental_rule_feature_checks`로 두 시험을 실행한다.

여덟 기능 중 하나만 빠진 합성 노드에서 각각 단독과 조합을 보내면 16건 모두 409다. `Q-1967`에서는 `lb-metrics`만 빠지면 둘 다 409, `sdn-services`만 빠지면 단독 409, `any`는 201이다. 이 비교는 섞인 판으로 실제 교체할 때의 동작을 입증하지 않는다.

```rust
#[tokio::test]
async fn incremental_rule_feature_checks() {
    use orbivisor_types::node::{FEATURES, LB_PROXY, LB_TLS, ROUTER_BGP, WIRE_ENCRYPTION, PORT_MIRROR, EVPN_ZONE, MEMORY_RECLAIM, USB_REDIRECT};
    for (absent, name, peer) in [
        (LB_PROXY,"sdn_lb_server_errors","sdn_lb_member_down"),
        (LB_TLS,"sdn_lb_certificate_expiring","sdn_lb_member_down"),
        (WIRE_ENCRYPTION,"wire_encryption_failed","node_offline"),
        (PORT_MIRROR,"port_mirror_failed","node_offline"),
        (ROUTER_BGP,"router_bgp_down","node_offline"),
        (EVPN_ZONE,"evpn_down","node_offline"),
        (MEMORY_RECLAIM,"vm_metric","vm_failed"),
        (USB_REDIRECT,"usb_disconnected","vm_failed"),
    ] {
        let rig = Rig::start().await;
        let admin = rig.env.admin().await;
        rig.target("ops", "json").await;
        add_node(&rig.env, "old", NodeStatus {
             online: true,
             features: FEATURES.iter().filter(|f| **f != absent).map(|f| f.to_string()).collect(),
             ..NodeStatus::default()
        }).await;
        let leaf = if name=="vm_metric" {json!({"kind":"vm_metric","metric":"mem_refault","op":"gt","value":111})} else {json!({"kind": name})};
        let any = json!({"kind": "any", "of": [leaf.clone(), {"kind":peer}]});
        for (i,cond) in [leaf,any].iter().enumerate() {
            let (status,body) = admin.post("/alert-rules", json!({"name":format!("review{i}"),"spec":{"condition":cond,"severity":"warning","targets":["ops"]}})).await;
            println!("{absent} at {i}: {status:?}, code={}",body["code"]);
            assert_eq!(status,StatusCode::CONFLICT,"{absent} {i}: {body}");
            assert_eq!(body["code"],"cluster_upgrading");
        }
    }
}

#[tokio::test]
async fn review_mixed_rules() {
    use orbivisor_types::node::{FEATURES, LB_METRICS, SDN_SERVICES};
    for absent in [LB_METRICS, SDN_SERVICES] {
        let rig = Rig::start().await;
        let admin = rig.env.admin().await;
        rig.target("ops", "json").await;
        add_node(&rig.env, "old", NodeStatus {
             online: true,
             features: FEATURES.iter().filter(|f| **f != absent).map(|f| f.to_string()).collect(),
             ..NodeStatus::default()
        }).await;
        let leaf = json!({"kind": "sdn_lb_no_members"});
        let any = json!({"kind": "any", "of": [leaf.clone(), {"kind":"sdn_lb_autoscale_max"}]});
        for (i,cond) in [leaf,any].iter().enumerate() {
            let (status,body) = admin.post("/alert-rules", json!({"name":format!("review{i}"),"spec":{"condition":cond,"severity":"warning","targets":["ops"]}})).await;
            println!("without {absent} at {i}: {status:?}, code={}",body["code"]);
            if i == 0 || absent == LB_METRICS {
                assert_eq!(status, StatusCode::CONFLICT);
                assert_eq!(body["code"],"cluster_upgrading");
            } else {
                assert_eq!(status,StatusCode::CREATED);
            }
        }
        if absent == LB_METRICS {
            let (status, body) = admin.post("/alert-rules/sdn-defaults",json!({"targets":["ops"]})).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["created"].as_array().unwrap().len(), 10);
            assert_eq!(body["existing"], json!([]));
        }
    }
}
```

### 웹 조건과 화면

`web/src/review.test.tsx`에 아래 내용을 저장하고 `web`에서 `pnpm exec vitest run src/review.test.tsx`를 실행한다. `Q-1506`의 웹 규칙 식, `Q-1968`의 기능별 추천 수, `Q-1971`·`Q-1975`의 이중화 목록, `Q-1988`·`Q-1989`의 검색·이전 응답, `Q-2001`의 격리망 초점 등을 확인한다.

```tsx
import { screen,waitFor } from "@testing-library/react";
import i18n from "@/i18n";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { VmListPage } from "@/vms/VmListPage";
import { guestMemory } from "@/vms/facts";
import { sampleGraph } from "@/test/topology";
import { filterGraph,impactOf } from "@/topology/model";
import { vipText,healthText,vmText } from "@/topology/parts";
import { SDN_DEFAULTS, takenDefaults } from "@/alerts/rules";
import { parseRule,printRule } from "@/rules/expr";
it("filtered impact",()=>{
 const g=sampleGraph();
 Object.assign(g.vms[1],{node:"node-a",power:"running"});
 g.load_balancers[0].members.push({vm:g.vms[1].id,ip:"10.10.0.3",health:"online"});
 const a=impactOf(g,"node-a"), b=impactOf(filterGraph(g,{query:"10.10.0.2"}),"node-a");
 expect(a.lbs[0]).toMatchObject({before:2,after:0});
 expect(b.lbs[0]).toMatchObject({before:2,after:1});
});
it("legacy response",()=>{
 const lb:any={...sampleGraph().load_balancers[0]}; delete lb.ports;
 expect(()=>vipText(lb)).toThrow(TypeError);
});
it("unassigned IP, unchecked and addresses",()=>{
 const g=sampleGraph(),t:any=(k:string)=>k;
 delete g.floating_ips[0].vm;
 expect(filterGraph(g,{query:"203.0.113.120"}).networks).toHaveLength(0);
 const lb=g.load_balancers[0];lb.members[0].health="unchecked";
 expect(healthText(t,lb)).toBe("topology.path.targets");
 const v=g.vms[0];v.nics.push({network:v.nics[0].network,ips:["10.10.0.4"]});
 expect(vmText(t,v,v.nics[0].network)).toMatch(/10.10.0.2.*10.10.0.4/);
});
it("direct FT list",async()=>{
 for(const lang of ["en","ko"]) delete i18n.getResourceBundle(lang,"translation").ft;
 const base=vm("early","running");mockLists({vm:[vm("early","running",{spec:{...base.spec,ft:{}}})],node:[NODE]});
 renderPage(<VmListPage/>);
 const row=(await screen.findByRole("link",{name:"early"})).closest("tr");
 await waitFor(()=>expect(row).toHaveTextContent("PrimaryNot started"));
 expect(screen.queryByText("Secondary")).toBeNull();
});
it("guest memory guard",()=>{
 const guest:any={state:"answered",info:{metrics:{mem_total:1048576,mem_available:2097152}}};
 expect(guestMemory(vm("up","running"),guest)).toEqual({used:0,total:1});
 expect(guestMemory(vm("off","stopped"),guest)).toBeNull();
 guest.info.metrics.mem_total=0;
 expect(guestMemory(vm("up","running"),guest)).toBeNull();
});
it("sdn defaults",()=>{
 expect(SDN_DEFAULTS).toHaveLength(12);
 expect(takenDefaults(SDN_DEFAULTS,["default-sdn-quorum-lost","sdn-sync-failed"])).toEqual(["default-sdn-quorum-lost","sdn-sync-failed","sdn-quorum-lost"]);
});
it.each([{kind:"wire_encryption_failed"},{kind:"port_mirror_failed"},{kind:"router_bgp_down"},{kind:"sdn_lb_certificate_expiring",days:14},{kind:"sdn_lb_server_errors",percent:5},{kind:"evpn_down"},{kind:"pool_path_down"}])("rule $kind",(c:any)=>{
 const printed=printRule(c,0);
 console.log(c.kind,printed);
 if (!c.kind.startsWith("sdn_lb_")) {expect(()=>parseRule(printed)).toThrow(/unknown condition/);return;}
 expect(parseRule(printed)).toEqual({condition:c,forSecs:0});
});

import { bundleUse } from "@/settings/UpdateBundles";
it("older rollback",()=>{
 const versions=["3.0.0","2.0.0","1.0.0","0.1.0"].map(version=>({id:version,version})) as any;
 const uses=bundleUse(versions,[{version:"3.0.0"}],"1.0.0");
 expect(versions.map((b:any)=>uses.get(b.id))).toEqual(["current","rollback","older",undefined]);
});

import { http, HttpResponse } from "msw";
import { apiUrl, server } from "@/test/server";
import { TopologyPage } from "@/topology/TopologyPage";
it("focus isolated outside",async()=>{
 mockLists({});
 server.use(http.get(apiUrl("/network-topology"),()=>HttpResponse.json(sampleGraph())));
 renderPage(<TopologyPage/>, { path:"/networks/topology", url:"/networks/topology?focus=outside:isolated"});
 const text=await screen.findAllByText("topology.path.isolated");
 expect(text[0]).toBeVisible();
 for(const lang of ["en","ko"])expect(i18n.getResource(lang,"translation","topology.path.isolated")).toBeUndefined();
});
it("VM memory metric round trip",()=>{
 const c:any={kind:"vm_metric",metric:"mem_refault",op:"gt",value:111};
 expect(parseRule(printRule(c,0))).toEqual({condition:c,forSecs:0});
});
it("USB expression",()=>{
 const c:any={kind:"usb_disconnected"};
 expect(()=>parseRule(printRule(c,0))).toThrow(/unknown condition/);
});
it("sdn filters feature-limited conditions",()=>{
 for(const [features,expected] of [[[],8],[["lb-proxy","lb-tls"],10],[["lb-proxy","lb-tls","lb-metrics"],12]] as const){
   expect(SDN_DEFAULTS.filter(r=>!r.feature||(features as readonly string[]).includes(r.feature))).toHaveLength(expected);
 }
});
```

### USB 삭제 확인 중 목록 갱신

`web/src/usb/usb.test.tsx`를 같은 디렉터리의 `review-usb.test.tsx`로 복사하고 아래 블록을 덧붙인다. `web`에서 `pnpm exec vitest run src/usb/review-usb.test.tsx -t 'review Q-1997'`로 실행한다. 삭제 확인창을 연 뒤 두 참조의 순서와 객체를 바꾸자 PUT 본문에 두 장치가 모두 남았다. 모의 서버는 요청을 기록하고 응답을 돌려준다. 실제 서버의 저장이나 물리 장치 분리까지 확인하지 않았다.

```tsx
import { useState } from "react";
import { act } from "@testing-library/react";

it("review Q-1997 refreshes the USB list during confirmation", async () => {
  const second = refTo(A, PLAIN);
  const initial = web([REF, second]);
  mockLists({ node: [A, B], vm: [initial] });
  const sent: { spec: Vm["spec"] }[] = [];
  server.use(http.put(apiUrl("/vms/:key"), async ({request}) => {
    sent.push(await request.json() as {spec: Vm["spec"]});
    return HttpResponse.json(initial);
  }));
  let refresh!: (v: Vm) => void;
  function Show() {
    const [v, setVm] = useState(initial);
    refresh = setVm;
    return <VmUsbSection vm={v} />;
  }
  renderPage(<Show />, {as: ADMIN});
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", {name: "Remove HASP"}));
  const changed = [{ ...second }, { ...REF }];
  await act(async () => refresh({...initial, revision: initial.revision + 1, spec: {...initial.spec, usb: changed}}));
  await user.click(await screen.findByRole("button", {name: "Remove"}));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec.usb).toEqual(changed);
});
```

### 이중화 보조 노드의 보장량

`crates/orbivisor-api/src/scheduler.rs`에서 `the_secondary_avoids_the_primary_zone` 시험의 `#[test]` 바로 앞에 아래 시험을 추가한다. 앞에서 구성한 `libs` 배열로 `cargo test --locked --offline -j5 --no-fail-fast --lib "${libs[@]}" review_ft_second_copy_guarantee`를 실행한다.

`Q-2000`에서 보조 후보의 VM용 메모리는 8192 MiB다. 메모리 배율 150%에서 5120 MiB VM의 보조를 받아들인 뒤 사본 포함 보장 합은 10240 MiB였다. 배율만 100%로 바꾸면 거부했다. 후보 선택 함수와 점유 계산을 검사했다. 실제 이중화 가동이나 메모리 부족은 재현하지 않았다.

```rust
    #[test]
    fn review_ft_second_copy_guarantee() {
        let a = ft_node("a", 16384, "east");
        let b = ft_node("b", 8192, "west");
        let mut vm = ft_vm("vm", &a);
        vm.spec.memory_mib = 5120;
        vm.spec.ft.as_mut().unwrap().secondary_node = Some(b.id);
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm.clone()],
            limits: limits(400, 150),
            reclaim: true,
            ..Default::default()
        };
        let assign = Assign::default();
        assert_eq!(inv.room(&b, &[vm.id], &assign).memory_mib, 12288);
        assert_eq!(pick_ft_secondary(&vm, &inv, a.id), Ok(b.id));
        assert_eq!(placement::guaranteed(&b, &inv, &assign, &[]), 10240);
        inv.limits = limits(400, 100);
        assert!(pick_ft_secondary(&vm, &inv, a.id).is_err());
    }
```
