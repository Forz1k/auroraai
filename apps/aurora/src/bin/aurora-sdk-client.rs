fn main() -> std::process::ExitCode {
    let _installed_lease = aurora_layout::hold_or_exit();
    if let Err(e) = aurora_core::sdk::loopback::console::client(std::env::args().skip(1)) {
        eprintln!("Локальный SDK завершён без повторного подключения: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
