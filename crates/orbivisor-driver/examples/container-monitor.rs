//! 데몬 없이 컨테이너의 지킴이와 루트 만들기만 띄우는 실행 파일(`tests/container.rs`의 `ORBIVISOR_TEST_DAEMON`). 데몬의 하위 명령과 인자가 같다.

#[cfg(target_os = "linux")]
fn main() -> Result<(), orbivisor_driver::error::DriverError> {
    let dir = std::env::args_os().nth(2).expect("the state directory");
    if std::env::args().nth(1).as_deref() == Some("container-unpack") {
        return orbivisor_driver::container::unpack_helper(dir.as_ref())
            .map_err(orbivisor_driver::error::DriverError::StartFailed);
    }
    orbivisor_driver::container::monitor::run(dir.as_ref())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
