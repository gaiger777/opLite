//! `cluster ca rotate`(계획 171 §6): 새 클러스터 CA와 복구 코드를 이 컴퓨터에서 만들고, 노드들이 새 CA를 함께 믿게 하고, 노드
//! 인증서를 새 CA로 서명한 뒤 옛 CA를 버린다. 도중에 끊겨도 다시 부르면 이어 간다. 이어 갈 때마다 새 코드로 새 CA의 잠근 키를
//! 풀어 보므로, 서버가 새 CA를 바꿔치기했으면 여기서 걸린다.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::Args;
use orbivisor_pki::lock::{RecoveryCode, lock, unlock};
use orbivisor_pki::{ClusterCa, fingerprint, rotation};
use orbivisor_types::ca::{CaStep, LockedCaKey};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ask::{Confirm, clean};
use crate::ca::{
    Approver, NodeKeys, RecoveryCodeArgs, Requests, parse_node_key, read_file, sign_waiting,
};
use crate::client::{Client, NotLoggedIn};

/// 한 단계를 기다리는 시간. 넘으면 멈추고, 다시 부르면 이어 간다.
const WAIT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_secs(2);
const PATH: &str = "/cluster/ca/rotation";

#[derive(Debug, Args)]
pub struct RotateArgs {
    /// 기존 CA의 서명 없이 교체한다(복구 코드를 분실했거나 기존 키가 유출됐을 때).
    /// 노드마다 root가 `orbivisord trust-ca <지문>`을 실행해야 한다.
    #[arg(long, conflicts_with_all = ["finish", "abort"])]
    confirm_on_nodes: bool,
    /// 노드에서 `trust-ca`가 출력한 값 그대로(노드마다 하나). 이 키는 확인 없이 서명한다.
    #[arg(long, value_name = "NODE=KEYS", value_parser = parse_node_key, requires = "confirm_on_nodes")]
    node_key: Vec<(Uuid, Vec<String>)>,
    /// 기존 CA를 폐기하고 완료한다. 되돌릴 수 없다. 그 전에 새 지문을 다른 CLI·원격 클러스터·자동화 도구에 추가한다.
    #[arg(long, conflicts_with = "abort")]
    finish: bool,
    /// 기존 CA로 롤백한다(`--finish` 전에만 가능).
    #[arg(long)]
    abort: bool,
    /// 확인을 생략한다.
    #[arg(long)]
    yes: bool,
    /// 새 복구 코드의 파일. 시작할 때는 화면에 표시하는 대신 여기에 새로 생성하고(0600), 이어서 진행할 때는 여기서 읽는다.
    #[arg(long, value_name = "FILE")]
    new_recovery_code_file: Option<PathBuf>,
    /// 현재(기존) 복구 코드. CA 키가 잠긴 클러스터에서 시작할 때 사용한다.
    #[command(flatten)]
    code: RecoveryCodeArgs,
}

#[derive(Deserialize)]
struct Rotation {
    step: CaStep,
    new_ca_pem: String,
    new_key: LockedCaKey,
    confirm_on_nodes: bool,
}

#[derive(Deserialize)]
struct Node {
    id: Uuid,
    name: String,
    address: String,
    witness: bool,
    #[serde(default)]
    ca: Option<NodeTrust>,
}

#[derive(Deserialize)]
struct NodeTrust {
    trusted: Vec<String>,
}

#[derive(Deserialize)]
struct View {
    cluster: Uuid,
    name: String,
    ca_pem: String,
    #[serde(default)]
    locked: Option<LockedCaKey>,
    #[serde(default)]
    rotation: Option<Rotation>,
    nodes: Vec<Node>,
    waiting: Vec<String>,
}

impl View {
    async fn get(client: &Client) -> anyhow::Result<Self> {
        Ok(serde_json::from_value(client.get(PATH).await?)?)
    }

    /// 도는 교체. 없으면 오류다.
    fn running(&self) -> anyhow::Result<&Rotation> {
        self.rotation
            .as_ref()
            .context("the cluster CA is not being replaced")
    }
}

/// 이 CLI가 믿는 CA를 바꾸어 저장한다.
pub(crate) type Pin<'a> = &'a mut (dyn FnMut(&str) -> anyhow::Result<()> + Send);

pub async fn run(
    client: &Client,
    args: RotateArgs,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
    pin: Pin<'_>,
) -> anyhow::Result<()> {
    let mut keys = NodeKeys::new();
    for (id, key) in &args.node_key {
        if keys.insert(*id, key.clone()).is_some() {
            bail!("--node-key was given twice for node {id}; ask each node again");
        }
    }
    let Some(pinned) = &client.ca_pem else {
        bail!(
            "this CLI does not pin the cluster CA; log in to a node address with \
             `orbivisorctl login --server https://<node>:8006 --ca-fingerprint <fingerprint>` first"
        );
    };
    let view = View::get(client).await?;
    // 서버가 말하는 지금 CA가 이 CLI가 믿는 CA인지. 아니면 서버의 말로 새 CA를 만들지 않는다.
    if !rotation::fingerprints(pinned)?.contains(&fingerprint(&view.ca_pem)?) {
        bail!("the cluster CA the server reports is not the one this CLI trusts; log in again");
    }
    if args.finish {
        return finish(client, view, &args, out, confirm, pin).await;
    }
    if args.abort {
        return abort(client, view, &args, out, confirm, pin).await;
    }
    let (new, view) = match &view.rotation {
        None => start(client, &view, &args, out, &mut *confirm).await?,
        Some(r) if r.step == CaStep::Abort => {
            bail!("the replacement is being undone; run this with --abort to end it")
        }
        Some(r) => {
            writeln!(out, "continuing the replacement of the cluster CA")?;
            (unlock_new(&view, r, &args)?, view)
        }
    };
    let next = fingerprint(&new.cert_pem)?;
    let r = view.running()?;
    let mut step = r.step;
    // 이어 갈 때 서버의 말만 믿지 않는다.
    let on_nodes = r.confirm_on_nodes || args.confirm_on_nodes;
    if step == CaStep::Trust {
        if on_nodes {
            writeln!(
                out,
                "run this as root on every node and keep what it prints:\n  orbivisord trust-ca {next}\n\
                 if this command stops, run it again WITH --confirm-on-nodes"
            )?;
        }
        writeln!(out, "step 1 of 2: every node trusts the new CA")?;
        wait(client, &next, CaStep::Trust, None, out).await?;
        ask_every_node(client, &view, &next, out).await?;
        advance(client, CaStep::Trust, &next).await?;
        step = CaStep::Reissue;
    }
    if step == CaStep::Reissue {
        writeln!(
            out,
            "step 2 of 2: every node gets a certificate of the new CA"
        )?;
        if on_nodes && args.yes && keys.is_empty() {
            bail!(
                "every node trusts the new CA; run this again with --confirm-on-nodes and the --node-key \
                 that `orbivisord trust-ca` printed on each node"
            );
        }
        let mut approver = Approver {
            keys: on_nodes.then_some(keys),
            yes: args.yes,
            confirm,
            decided: HashMap::new(),
        };
        let sign = Some((&new, &mut approver));
        wait(client, &next, CaStep::Reissue, sign, out).await?;
    }
    writeln!(
        out,
        "\nevery node is ready. Before the last step, add the new CA fingerprint\n  {next}\n\
         next to the old one wherever this cluster is pinned: other clusters (orbivisorctl remote),\n\
         the Terraform provider, the Kubernetes integration and scripts.\n\
         HAProxy and Prometheus need the new CA certificate itself (/api/v1/cluster/ca/next) appended to their\n\
         CA file. Other orbivisorctl users log in again after the last step. Then run:\n  orbivisorctl cluster ca rotate --finish"
    )?;
    Ok(())
}

/// 새 CA를 만들어 교체를 시작한다. 복구 코드는 보인 뒤 다시 입력받아 적어 두었는지 확인한다.
async fn start(
    client: &Client,
    view: &View,
    args: &RotateArgs,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<(ClusterCa, View)> {
    if !view.waiting.is_empty() {
        bail!("cannot start now:\n  {}", clean_lines(&view.waiting));
    }
    writeln!(
        out,
        "This replaces the CA of cluster {}. Every node restarts its daemon a few times, one node at a\n\
         time; VMs keep running. Nodes cannot join until it ends.",
        clean(&view.name)
    )?;
    if !args.yes && !confirm("Start?")? {
        bail!("nothing was changed");
    }
    let new = ClusterCa::generate(&view.name)?;
    let signature = match &view.locked {
        Some(locked) if !args.confirm_on_nodes => {
            writeln!(out, "the CURRENT recovery code signs the new CA")?;
            let old = unlock(locked, &args.code.read()?, view.cluster, &view.ca_pem)?;
            Some(rotation::cross_sign(&old, &new.cert_pem)?)
        }
        // 잠그지 않은 클러스터는 서버가 옛 키로 서명한다.
        _ => None,
    };
    let code = new_code(args, out)?;
    let body = json!({
        "new_ca_pem": new.cert_pem,
        "new_key": lock(&new, &code, view.cluster)?,
        "signature": signature,
        "confirm_on_nodes": args.confirm_on_nodes,
    });
    let view: View = serde_json::from_value(client.post(PATH, &body).await?)?;
    if view.running()?.new_ca_pem != new.cert_pem {
        bail!("the server started with another CA; run this with --abort");
    }
    Ok((new, view))
}

fn new_code(args: &RotateArgs, out: &mut (dyn Write + Send)) -> anyhow::Result<RecoveryCode> {
    let code = RecoveryCode::generate();
    if let Some(file) = &args.new_recovery_code_file {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)
            .and_then(|mut f| {
                f.write_all(code.reveal().as_bytes())?;
                f.write_all(b"\n")?;
                f.sync_all()
            })
            .with_context(|| format!("cannot write {}", file.display()))?;
        writeln!(
            out,
            "the NEW recovery code is in {}; keep it off the cluster",
            file.display()
        )?;
        return Ok(code);
    }
    writeln!(
        out,
        "\nNEW recovery code (shown once; keep it off the cluster):\n\n  {}\n",
        *code.reveal()
    )?;
    for _ in 0..3 {
        let again = Zeroizing::new(rpassword::prompt_password("type the NEW recovery code: ")?);
        match RecoveryCode::parse(&again) {
            Ok(again) if *again.reveal() == *code.reveal() => return Ok(code),
            Ok(_) => writeln!(out, "that is another code")?,
            Err(e) => writeln!(out, "{e}")?,
        }
    }
    bail!("the code was not confirmed; nothing was changed")
}

/// 새 코드로 새 CA의 키를 푼다. 풀리면 서버의 새 CA는 코드의 주인이 만든 것이다.
fn unlock_new(view: &View, r: &Rotation, args: &RotateArgs) -> anyhow::Result<ClusterCa> {
    let text = Zeroizing::new(match &args.new_recovery_code_file {
        Some(file) => read_file(file)?,
        None => rpassword::prompt_password("NEW recovery code: ")?,
    });
    let code = RecoveryCode::parse(&text)?;
    unlock(&r.new_key, &code, view.cluster, &r.new_ca_pem).context(
        "this code does not open the new CA; if it is lost, undo the replacement with --abort",
    )
}

/// 모든 노드가 `step`을 마칠 때까지 기다린다. `sign`이 있으면 그동안 오는 요청에 서명한다. 노드가 차례로 다시 시작하므로 답이
/// 없는 것은 견딘다.
async fn wait(
    client: &Client,
    next: &str,
    step: CaStep,
    mut sign: Option<(&ClusterCa, &mut Approver<'_>)>,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let since = Instant::now();
    let (mut shown, mut shown_refused) = (String::new(), String::new());
    loop {
        let state = match View::get(client).await {
            Ok(view) => {
                let r = view.running()?;
                if fingerprint(&r.new_ca_pem)? != next || r.step != step {
                    bail!("the replacement changed in the meantime; run this again");
                }
                if view.waiting.is_empty() {
                    return Ok(());
                }
                clean_lines(&view.waiting)
            }
            Err(e) if e.is::<NotLoggedIn>() => return Err(e),
            Err(e) => format!("{e:#}"),
        };
        if state != shown {
            writeln!(out, "  {state}")?;
            shown = state;
        }
        if let Some((ca, approver)) = &mut sign
            && let Ok(requests) = Requests::get(client).await
        {
            if requests.ca_pem != ca.cert_pem {
                bail!("the server asks for certificates of another CA; run this with --abort");
            }
            let refused = requests.refused();
            if !refused.is_empty() {
                let text = format!(
                    "certificate requests were refused:\n  {}",
                    clean_lines(&refused)
                );
                // 옛 키를 훔친 사람의 요청일 수 있다. 진짜 노드의 것은 계속 기다린다.
                if approver.keys.is_none() {
                    bail!(text);
                }
                if text != shown_refused {
                    writeln!(out, "  {text}")?;
                    shown_refused = text;
                }
            }
            // 받는 노드가 다시 시작하는 중이면 다음 번에 한다.
            let list = approver.approved(&requests, out)?;
            if let Err(e) = sign_waiting(client, &list, ca, out).await {
                writeln!(out, "  {e:#}; trying again")?;
            }
        }
        if since.elapsed() > WAIT {
            bail!("still waiting; fix the cause and run this again to continue");
        }
        tokio::time::sleep(POLL).await;
    }
}

/// 노드마다 직접 물어 도는 데몬이 옛 CA와 새 CA `next` 둘만 믿는지 본다. 상태의 말만 믿고 넘어가면 그 노드가 통신에서 떨어질 수
/// 있다. 위트니스에는 API가 없어 상태로 본다.
async fn ask_every_node(
    client: &Client,
    view: &View,
    next: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let both = json!([fingerprint(&view.ca_pem)?, next]);
    let scheme = client.base.split("://").next().unwrap_or("https");
    for n in view.nodes.iter().filter(|n| !n.witness) {
        let base = format!("{scheme}://{}", n.address);
        let node = Client::new(&base, client.token.clone(), client.ca_pem.clone())?;
        let answer: Value = node.get("/cluster/ca/trust").await.with_context(|| {
            format!(
                "cannot ask node {} at {}; run this where every node can be reached",
                clean(&n.name),
                clean(&n.address)
            )
        })?;
        if answer["node"] != json!(n.id) {
            bail!("another node answers at {}", clean(&n.address));
        }
        if answer["trusted"] != both {
            bail!(
                "node {} does not trust exactly the old and the new CA",
                clean(&n.name)
            );
        }
        writeln!(out, "  node {} trusts the new CA", clean(&n.name))?;
    }
    Ok(())
}

async fn advance(client: &Client, step: CaStep, next: &str) -> anyhow::Result<()> {
    let body = json!({ "step": step, "new_ca": next });
    client.post(&format!("{PATH}/advance"), &body).await?;
    Ok(())
}

/// 노드가 모두 `ca` 하나만 믿을 때까지 기다린 뒤 이 CLI도 그것만 믿는다.
async fn settle(
    client: &Client,
    ca_pem: &str,
    out: &mut (dyn Write + Send),
    pin: Pin<'_>,
) -> anyhow::Result<()> {
    let only = [fingerprint(ca_pem)?];
    let since = Instant::now();
    loop {
        match View::get(client).await {
            Ok(view) => {
                let left = view
                    .nodes
                    .iter()
                    .filter(|n| n.ca.as_ref().is_none_or(|ca| ca.trusted != only))
                    .count();
                if left == 0 {
                    break;
                }
            }
            Err(e) if e.is::<NotLoggedIn>() => return Err(e),
            Err(_) => {}
        }
        if since.elapsed() > WAIT {
            bail!("some nodes still trust the other CA; they drop it when they restart");
        }
        tokio::time::sleep(POLL).await;
    }
    if client.ca_pem.is_some() {
        pin(ca_pem)?;
    }
    writeln!(out, "every node trusts only {}", only[0])?;
    Ok(())
}

async fn finish(
    client: &Client,
    view: View,
    args: &RotateArgs,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
    pin: Pin<'_>,
) -> anyhow::Result<()> {
    let Some(r) = &view.rotation else {
        // 끝낸 뒤에 끊겼다: 이 CLI가 아직 둘을 믿으면 마저 한다.
        let both = match &client.ca_pem {
            Some(pem) => rotation::fingerprints(pem)?.len() > 1,
            None => false,
        };
        if !both {
            bail!("the cluster CA is not being replaced");
        }
        return settle(client, &view.ca_pem, out, pin).await;
    };
    if r.step != CaStep::Reissue || !view.waiting.is_empty() {
        bail!(
            "not ready to finish; run this without --finish first\n  {}",
            clean_lines(&view.waiting)
        );
    }
    // 되돌릴 수 없는 일에 앞서 새 코드가 있는지, 새 CA가 그 주인의 것인지 본다.
    let new = unlock_new(&view, r, args)?;
    let next = fingerprint(&new.cert_pem)?;
    ask_every_node(client, &view, &next, out).await?;
    writeln!(
        out,
        "Clients that trust only the old CA stop working. The new fingerprint is\n  {next}"
    )?;
    if !args.yes && !confirm("Drop the old CA? This cannot be undone.")? {
        bail!("nothing was changed");
    }
    // 노드가 하나씩 새 인증서로 바꾸는 동안 둘 다 믿는다.
    let mut client = client.clone();
    if client.ca_pem.is_some() {
        let both = format!("{}\n{}", view.ca_pem.trim_end(), new.cert_pem);
        pin(&both)?;
        client = Client::new(&client.base, client.token.clone(), Some(both))?;
    }
    advance(&client, CaStep::Reissue, &next).await?;
    writeln!(out, "the cluster CA was replaced; its key is locked")?;
    settle(&client, &new.cert_pem, out, pin).await
}

async fn abort(
    client: &Client,
    view: View,
    args: &RotateArgs,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
    pin: Pin<'_>,
) -> anyhow::Result<()> {
    let r = view.running()?;
    let next = fingerprint(&r.new_ca_pem)?;
    if r.step != CaStep::Abort {
        if !args.yes && !confirm("Go back to the old CA?")? {
            bail!("nothing was changed");
        }
        let body = json!({ "step": r.step, "new_ca": next });
        client.post(&format!("{PATH}/abort"), &body).await?;
    }
    wait(client, &next, CaStep::Abort, None, out).await?;
    advance(client, CaStep::Abort, &next).await?;
    writeln!(out, "the replacement of the cluster CA was undone")?;
    settle(client, &view.ca_pem, out, pin).await
}

fn clean_lines(lines: &[String]) -> String {
    let lines: Vec<String> = lines.iter().map(|l| clean(l)).collect();
    lines.join("\n  ")
}
