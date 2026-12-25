//! 리더에게 실행 기록을 내준다(계획 170-2, RPC `ReadExecLog`): PCR 10의 quote를 **먼저** 만들고 커널 기록을 읽는다 — 그사이에 는 줄은
//! 뒤에 붙으므로 리더가 앞부분을 quote에 맞춘다. 헤더는 감시([`crate::exec_watch`])가 모은 근거 파일이다.

use std::collections::HashSet;
use std::path::Path;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_peer::exec_log::{
    ExecLogReply, ExecLogRequest, ExecLogSource, MAX_HEADER_CHUNK, MAX_LOG_CHUNK,
};
use orbivisor_types::ima::IMA_PCR;

use crate::attest::AttestEnv;
use crate::exec_watch::ExecEnv;

pub struct ExecLog {
    pub attest: AttestEnv,
    pub env: ExecEnv,
}

#[async_trait]
impl ExecLogSource for ExecLog {
    async fn read(&self, req: ExecLogRequest) -> Result<ExecLogReply, String> {
        let mut reply = ExecLogReply::default();
        if let Some(nonce) = &req.nonce {
            reply.quote = Some(crate::attest::quote_pcrs(&self.attest, nonce, &[IMA_PCR]).await?);
            reply.keys = crate::exec_watch::key_blocks(&self.env).await;
        }
        let log = self.env.ima.join("binary_runtime_measurements");
        let evidence = self.env.evidence();
        tokio::task::spawn_blocking(move || {
            (reply.log, reply.more_log) = chunk(&log, req.from)?;
            (reply.headers, reply.next_header) =
                headers(&evidence, &req.have, req.after.as_deref())?;
            Ok(reply)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

/// `from`부터의 기록 조각과 남은 것이 있는지. 다시 켠 노드의 기록은 `from`보다 짧을 수 있다(빈 조각).
fn chunk(log: &Path, from: u64) -> Result<(String, bool), String> {
    let bytes = std::fs::read(log).map_err(|e| format!("cannot read the IMA log: {e}"))?;
    let from = usize::try_from(from).unwrap_or(usize::MAX);
    let rest = bytes.get(from..).unwrap_or_default();
    let part = &rest[..rest.len().min(MAX_LOG_CHUNK)];
    Ok((STANDARD.encode(part), part.len() < rest.len()))
}

/// 리더에게 없는 근거 헤더를 이름 차례로 `after` 다음부터. 파일 이름이 헤더의 sha256이다. 남았으면 마지막으로 실은 이름도.
fn headers(
    evidence: &Path,
    have: &[String],
    after: Option<&str>,
) -> Result<(Vec<String>, Option<String>), String> {
    let have: HashSet<&str> = have.iter().map(String::as_str).collect();
    let mut names: Vec<String> = std::fs::read_dir(evidence)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        // 쓰는 중인 파일(`.tmp`)은 뺀다.
        .filter(|n| n.len() == 64 && !have.contains(n.as_str()) && Some(n.as_str()) > after)
        .collect();
    names.sort_unstable();
    let (mut out, mut size, mut last) = (Vec::new(), 0, None);
    for name in names {
        let bytes = match std::fs::read(evidence.join(&name)) {
            Ok(b) => b,
            // 감시가 그사이 지웠다.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot read a package header: {e}")),
        };
        if !out.is_empty() && size + bytes.len() > MAX_HEADER_CHUNK {
            return Ok((out, last));
        }
        size += bytes.len();
        out.push(STANDARD.encode(bytes));
        last = Some(name);
    }
    Ok((out, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_quote_comes_with_the_log_and_the_missing_headers() {
        let fake = crate::attest::tests::Fake::new();
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let env = ExecEnv {
            rpm: d.join("no-rpm"),
            key_file: d.join("key.asc"),
            ..ExecEnv::new(&d.join("sys"), &d.join("proc"), &d.join("data"))
        };
        std::fs::create_dir_all(&env.ima).unwrap();
        std::fs::create_dir_all(env.evidence()).unwrap();
        let key = "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nx\n-----END PGP PUBLIC KEY BLOCK-----\n";
        std::fs::write(&env.key_file, key).unwrap();
        std::fs::write(env.ima.join("binary_runtime_measurements"), "0123456789").unwrap();
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        for (name, body) in [(a.as_str(), "one"), (&b, "two"), ("c.tmp", "three")] {
            std::fs::write(env.evidence().join(name), body).unwrap();
        }
        let source = ExecLog {
            attest: fake.env.clone(),
            env: env.clone(),
        };
        let nonce = "ab".repeat(32);
        let req = |nonce: Option<&String>, from| ExecLogRequest {
            nonce: nonce.cloned(),
            from,
            have: vec![a.clone()],
            after: None,
        };
        let reply = source.read(req(Some(&nonce), 4)).await.unwrap();
        let quote = reply.quote.unwrap();
        assert_eq!(quote.nonce, nonce);
        assert_eq!(quote.pcrs.keys().copied().collect::<Vec<_>>(), [IMA_PCR]);
        assert_eq!(reply.log, STANDARD.encode("456789"));
        assert_eq!(reply.headers, [STANDARD.encode("two")]);
        assert_eq!(reply.keys, [key]);
        assert!(!reply.more_log && reply.next_header.is_none());
        // 이어 받기: quote와 키는 다시 만들지 않는다. 기록이 짧아졌으면 빈 조각이다.
        let reply = source.read(req(None, 99)).await.unwrap();
        assert!(reply.quote.is_none() && reply.keys.is_empty() && reply.log.is_empty());
        std::fs::write(fake.dir.join("fail-tpm2_quote"), "").unwrap();
        let err = source.read(req(Some(&nonce), 0)).await.unwrap_err();
        assert!(err.contains("tpm2_quote"), "{err}");
    }

    #[test]
    fn big_answers_are_cut() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        std::fs::write(&log, vec![1; MAX_LOG_CHUNK + 5]).unwrap();
        let (part, more) = chunk(&log, 0).unwrap();
        assert!(more);
        assert_eq!(STANDARD.decode(part).unwrap().len(), MAX_LOG_CHUNK);
        assert!(!chunk(&log, 5).unwrap().1);
        let evidence = dir.path().join("e");
        std::fs::create_dir(&evidence).unwrap();
        for i in 0..3 {
            let name = format!("{i:064}");
            std::fs::write(evidence.join(name), vec![1; MAX_HEADER_CHUNK / 2]).unwrap();
        }
        let (part, next) = headers(&evidence, &[], None).unwrap();
        assert_eq!((part.len(), next.clone()), (2, Some(format!("{:064}", 1))));
        let (part, next) = headers(&evidence, &[], next.as_deref()).unwrap();
        assert_eq!((part.len(), next), (1, None));
    }
}
