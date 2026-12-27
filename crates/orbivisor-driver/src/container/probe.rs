//! 이 노드가 컨테이너를 켤 수 있는지(`NodeStatus.containers`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_types::container::NodeContainers;

use crate::selinux::CONTAINER_DOMAIN;

/// 컨테이너 안의 실행을 기록에서 빼는 IMA 규칙(커널이 되돌려 보이는 꼴). 실행 파일 감시(계획 170)가 맨 앞에 쓴다.
pub const LEAVE_OUT_CONTAINERS: &str = "dont_measure obj_type=container_file_t";
/// cgroup v2와 idmap 마운트를 제대로 하는 판
const MIN_CRUN: (u32, u32) = (1, 8);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// 살피는 자리. 시험이 바꾼다.
#[derive(Debug, Clone)]
pub struct ProbeEnv {
    pub sys: PathBuf,
    pub proc: PathBuf,
    /// 이름이면 `PATH`에서 찾는다.
    pub crun: PathBuf,
    pub mount: PathBuf,
    /// lxcfs가 마운트되는 디렉터리
    pub lxcfs: PathBuf,
    /// SELinux 정책이 이 문맥을 아는지
    pub context_valid: fn(&str) -> bool,
    /// 강한 격리(계획 176)도 살핀다.
    pub isolation: Option<super::IsolationEnv>,
}

impl ProbeEnv {
    pub fn new(sys: &Path, proc: &Path) -> Self {
        Self {
            sys: sys.into(),
            proc: proc.into(),
            crun: "crun".into(),
            mount: "mount".into(),
            lxcfs: "/var/lib/lxcfs".into(),
            context_valid: crate::selinux::context_valid,
            isolation: None,
        }
    }
}

pub async fn probe(env: &ProbeEnv) -> NodeContainers {
    let reason = not_ready(env).await;
    NodeContainers {
        ready: reason.is_none(),
        reason,
        lxcfs: env.lxcfs.join("proc/meminfo").exists(),
        no_selinux: !has_selinux(env),
        isolation: match &env.isolation {
            Some(isolation) => Some(isolation.probe().await),
            None => None,
        },
    }
}

fn has_selinux(env: &ProbeEnv) -> bool {
    env.sys.join("fs/selinux/enforce").exists()
}

/// 켤 수 없는 까닭
async fn not_ready(env: &ProbeEnv) -> Option<String> {
    let mut version = tokio::process::Command::new(&env.crun);
    version
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let version = match tokio::time::timeout(VERSION_TIMEOUT, version.output()).await {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some("crun is not installed".into());
        }
        Ok(Err(e)) => return Some(format!("cannot run crun: {e}")),
        Err(_) => return Some("crun did not answer in time".into()),
    };
    if crun_version(&version).is_none_or(|v| v < MIN_CRUN) {
        let found = version.lines().next().unwrap_or_default();
        return Some(format!("crun 1.8 or newer is needed (found {found:?})"));
    }
    // 루트를 idmap으로 올린다(util-linux 2.39).
    let mount = tokio::process::Command::new(&env.mount)
        .arg("--version")
        .output()
        .await;
    if !mount.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("idmapping")) {
        return Some("the mount command cannot shift user IDs; util-linux 2.39 is needed".into());
    }
    if !env.sys.join("fs/cgroup/cgroup.controllers").exists() {
        return Some("this node does not use cgroup v2".into());
    }
    let namespaces = std::fs::read_to_string(env.proc.join("sys/user/max_user_namespaces"));
    if !namespaces.is_ok_and(|n| n.trim().parse::<u64>().is_ok_and(|n| n > 0)) {
        return Some("user namespaces are turned off (user.max_user_namespaces is 0)".into());
    }
    if has_selinux(env)
        && !(env.context_valid)(&format!("system_u:system_r:{CONTAINER_DOMAIN}:s0:c0,c1"))
    {
        return Some(
            "the SELinux policy has no container domain; install the container-selinux package"
                .into(),
        );
    }
    // 읽지 못하면(RPM이 아닌 노드) 우리가 넣은 규칙이 없다.
    let policy = std::fs::read_to_string(env.sys.join("kernel/security/ima/policy"));
    if policy.is_ok_and(|p| records_containers(&p)) {
        // SELinux가 없으면 감시가 컨테이너를 빼지 못하므로 다시 켜도 같다.
        let how = if has_selinux(env) {
            "restart this node"
        } else {
            "this node has no SELinux to leave them out; turn off the executable watch and restart this node"
        };
        return Some(format!(
            "the kernel already records every program that runs, including those in containers; {how}"
        ));
    }
    None
}

/// `crun version 1.31`의 (1, 31)
fn crun_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("crun version ")?.split(['.', '\n']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// IMA 정책 `policy`가 컨테이너 안의 실행도 기록하는지: 먼저 맞는 규칙이 이기므로 컨테이너를 빼는 줄이 실행을 기록하는 줄보다 앞이어야 한다.
fn records_containers(policy: &str) -> bool {
    let first = policy.lines().map(str::trim).find(|l| {
        *l == LEAVE_OUT_CONTAINERS
            || (l.starts_with("measure")
                && !l.contains("func=MODULE_CHECK")
                && !l.contains("func=KEXEC_KERNEL_CHECK"))
    });
    first.is_some_and(|l| l != LEAVE_OUT_CONTAINERS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Node {
        _dir: tempfile::TempDir,
        env: ProbeEnv,
    }

    impl Node {
        /// 컨테이너를 켤 수 있는 노드(SELinux 켜짐, 감시 꺼짐)
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path();
            let node = Self {
                env: ProbeEnv {
                    isolation: None,
                    sys: d.join("sys"),
                    proc: d.join("proc"),
                    crun: d.join("crun"),
                    mount: d.join("mount"),
                    lxcfs: d.join("lxcfs"),
                    context_valid: |c| c == "system_u:system_r:orbivisor_container_t:s0:c0,c1",
                },
                _dir: dir,
            };
            node.crun("crun version 1.31");
            node.program(
                &node.env.mount,
                "mount from util-linux 2.40.2 (idmapping, assert)",
            );
            node.write(&node.env.sys.join("fs/cgroup/cgroup.controllers"), "cpu\n");
            node.write(&node.env.sys.join("fs/selinux/enforce"), "1");
            node.write(
                &node.env.proc.join("sys/user/max_user_namespaces"),
                "22386\n",
            );
            node.policy("");
            node
        }

        fn write(&self, path: &Path, text: &str) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn program(&self, path: &Path, version: &str) {
            self.write(path, &format!("#!/bin/sh\necho '{version}'\n"));
            std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
        }

        fn crun(&self, version: &str) {
            self.program(&self.env.crun, version);
        }

        fn policy(&self, rules: &str) {
            self.write(&self.env.sys.join("kernel/security/ima/policy"), rules);
        }

        /// 켤 수 없는 까닭
        async fn reason(&self) -> String {
            let out = probe(&self.env).await;
            assert!(!out.ready);
            out.reason.unwrap()
        }

        async fn ready(&self) -> bool {
            let out = probe(&self.env).await;
            assert_eq!(out.ready, out.reason.is_none(), "{:?}", out.reason);
            out.ready
        }
    }

    #[tokio::test]
    async fn a_prepared_node_is_ready() {
        let n = Node::new();
        assert!(n.ready().await);
        assert!(!probe(&n.env).await.lxcfs);
        n.write(&n.env.lxcfs.join("proc/meminfo"), "");
        assert!(probe(&n.env).await.lxcfs);
    }

    #[tokio::test]
    async fn crun_must_be_new_enough() {
        let n = Node::new();
        for (version, ok) in [
            ("crun version 1.8", true),
            ("crun version 2.0.1", true),
            ("crun version 1.7.2", false),
            ("crun version 0.21", false),
            ("runc version 1.31", false),
        ] {
            n.crun(version);
            if ok {
                assert!(n.ready().await, "{version}");
            } else {
                assert!(n.reason().await.contains("crun 1.8"), "{version}");
            }
        }
        std::fs::remove_file(&n.env.crun).unwrap();
        assert!(n.reason().await.contains("crun is not installed"));
    }

    #[tokio::test]
    async fn mount_must_shift_ids() {
        let n = Node::new();
        n.program(&n.env.mount, "mount from util-linux 2.38 (selinux, assert)");
        assert!(n.reason().await.contains("util-linux 2.39"));
    }

    #[tokio::test]
    async fn the_kernel_must_have_cgroup2_and_user_namespaces() {
        let n = Node::new();
        n.write(&n.env.proc.join("sys/user/max_user_namespaces"), "0\n");
        assert!(n.reason().await.contains("max_user_namespaces"));
        let n = Node::new();
        std::fs::remove_file(n.env.sys.join("fs/cgroup/cgroup.controllers")).unwrap();
        assert!(n.reason().await.contains("cgroup v2"));
    }

    /// SELinux가 켜졌는데 컨테이너끼리 가르는 도메인이 없으면 켜지 않는다. 꺼진 노드(Debian)는 된다.
    #[tokio::test]
    async fn selinux_needs_the_container_domain() {
        let mut n = Node::new();
        n.env.context_valid = |_| false;
        assert!(n.reason().await.contains("container-selinux"));
        std::fs::remove_file(n.env.sys.join("fs/selinux/enforce")).unwrap();
        assert!(n.ready().await);
    }

    /// 컨테이너의 실행까지 기록하는 규칙이 이미 있으면 켜지 않는다(지울 수 없는 커널 메모리가 는다).
    #[tokio::test]
    async fn the_executable_watch_must_leave_out_containers() {
        let n = Node::new();
        let old = "measure func=BPRM_CHECK \nmeasure func=MMAP_CHECK mask=MAY_EXEC \n";
        n.policy(old);
        assert!(n.reason().await.contains("restart this node"));
        // 뒤에 붙인 규칙은 듣지 않는다.
        n.policy(&format!("{old}dont_measure obj_type=container_file_t \n"));
        assert!(n.reason().await.contains("restart this node"));
        n.policy(&format!("dont_measure obj_type=container_file_t \n{old}"));
        assert!(n.ready().await);
        // Secure Boot 커널이 스스로 넣는 규칙은 실행을 기록하지 않는다.
        n.policy(&format!(
            "measure func=MODULE_CHECK \ndont_measure obj_type=container_file_t \n{old}"
        ));
        assert!(n.ready().await);
        n.policy("appraise func=KEXEC_KERNEL_CHECK appraise_type=imasig \n");
        assert!(n.ready().await);
        // SELinux가 없으면 컨테이너를 빼는 규칙도 못 쓴다: 다시 켜기만 해서는 풀리지 않는다.
        std::fs::remove_file(n.env.sys.join("fs/selinux/enforce")).unwrap();
        n.policy(old);
        let reason = n.reason().await;
        assert!(reason.contains("turn off the executable watch"), "{reason}");
        std::fs::remove_file(n.env.sys.join("kernel/security/ima/policy")).unwrap();
        assert!(n.ready().await);
    }

    /// SELinux가 없으면 컨테이너끼리 가르는 겹 하나가 없다: 노드 상태에 적는다.
    #[tokio::test]
    async fn the_missing_selinux_layer_is_reported() {
        let n = Node::new();
        assert!(!probe(&n.env).await.no_selinux);
        std::fs::remove_file(n.env.sys.join("fs/selinux/enforce")).unwrap();
        assert!(probe(&n.env).await.no_selinux);
    }
}
