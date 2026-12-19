//! CRUSH 계층(계획 131-2): 노드 레이블 `room`·`row`·`rack`이 원하는 자리로 CRUSH 호스트를 옮긴다. 버킷을 만들고(`osd crush
//! add-bucket` — 이미 있으면 Ceph가 그대로 둔다) 위에서 아래로 바로 위 부모 밑에 두며(`osd crush move` — 이미 거기 있으면 그대로),
//! 마지막에 호스트를 옮긴다. 레이블이 없는 호스트는 `root=default`로 돌아간다. 빈 버킷은 지우지 않는다. 다시 해도 같은 결과다.

use orbivisor_types::ceph::CephCrushMove;

use super::host::{CephError, CephHost};

impl CephHost {
    /// 호스트들을 `moves`의 자리로 옮긴다(차례대로). 이름은 API가 확인한 것이다(Ceph 버킷 이름 규칙, 층·호스트끼리 겹치지 않음).
    pub async fn crush_sync(&self, moves: &[CephCrushMove]) -> Result<(), CephError> {
        for m in moves {
            let mut parent = "root=default".to_string();
            for (kind, name) in m.place.levels() {
                self.ceph(&["osd", "crush", "add-bucket", name, kind])
                    .await?;
                self.ceph(&["osd", "crush", "move", name, &parent]).await?;
                parent = format!("{kind}={name}");
            }
            self.ceph(&["osd", "crush", "move", &m.host, &parent])
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use orbivisor_types::ceph::CephCrushPlace;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::FakeRunner;
    use super::*;

    #[tokio::test]
    async fn moves_buckets_top_down_then_the_host() {
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), CephPaths::default(), CephOptions::default());
        host.crush_sync(&[
            CephCrushMove {
                host: "node1".into(),
                place: CephCrushPlace {
                    room: Some("hall".into()),
                    row: None,
                    rack: Some("r1".into()),
                },
            },
            CephCrushMove {
                host: "node2".into(),
                place: CephCrushPlace::default(),
            },
        ])
        .await
        .unwrap();
        let ran: Vec<String> = fake
            .calls()
            .into_iter()
            .map(|c| c.replace("ceph --connect-timeout 10 osd crush ", ""))
            .collect();
        assert_eq!(
            ran,
            [
                "add-bucket hall room",
                "move hall root=default",
                "add-bucket r1 rack",
                "move r1 room=hall",
                "move node1 rack=r1",
                "move node2 root=default",
            ]
        );
    }
}
