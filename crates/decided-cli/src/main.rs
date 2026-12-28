fn main() -> std::process::ExitCode {
    decided_cli::run(std::env::args().skip(1))
}
