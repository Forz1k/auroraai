fn main() -> std::process::ExitCode {
    if let Err(e) = aurora_core::sdk::loopback::console::host(std::env::args().skip(1)) {
        eprintln!("Локальный SDK завершён без повторного подключения: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
