//! 닫힌 저장소 파일(`cluster.redb`의 사본)이 무엇으로 찼는지 적는다(진단 — docs/reliability.md "저장소 파일 들여다보기").
//! 도는 노드의 파일에는 쓰지 않는다: 사본을 뜬 뒤 그 사본에 쓴다.
//!
//!   cargo run --release -p orbivisor-cluster --example describe_store -- /path/to/copy.redb

use std::collections::BTreeMap;

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};

const OBJECTS: TableDefinition<(&str, u128), &[u8]> = TableDefinition::new("objects");
const HISTORY: TableDefinition<(&str, u128, u64), &[u8]> = TableDefinition::new("history");
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: describe_store <file>")?;
    let path = std::path::Path::new(&path);
    for part in orbivisor_cluster::store::describe_file(path)?.split("; ") {
        println!("{part}");
    }
    let db = Database::open(path)?;
    let txn = db.begin_read()?;
    // 종류별 리소스 수·바이트
    let mut objects: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for item in txn.open_table(OBJECTS)?.iter()? {
        let (k, v) = item?;
        let e = objects.entry(k.value().0.to_string()).or_default();
        e.0 += 1;
        e.1 += v.value().len() as u64;
    }
    for (kind, (rows, bytes)) in objects {
        println!("objects/{kind} {rows} rows {} KiB", bytes / 1024);
    }
    // 종류별 이력 줄 수·바이트·리소스 수
    let mut history: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    let mut last = None;
    for item in txn.open_table(HISTORY)?.iter()? {
        let (k, v) = item?;
        let (kind, id, _) = k.value();
        let e = history.entry(kind.to_string()).or_default();
        e.0 += 1;
        e.1 += v.value().len() as u64;
        if last != Some((kind.to_string(), id)) {
            e.2 += 1;
            last = Some((kind.to_string(), id));
        }
    }
    for (kind, (rows, bytes, ids)) in history {
        println!(
            "history/{kind} {rows} rows {} KiB for {ids} resources",
            bytes / 1024
        );
    }
    for item in txn.open_table(META)?.iter()? {
        let (k, v) = item?;
        let v = v.value();
        let shown = String::from_utf8_lossy(&v[..v.len().min(120)]);
        println!("meta/{} {} bytes: {shown}", k.value(), v.len());
    }
    Ok(())
}
