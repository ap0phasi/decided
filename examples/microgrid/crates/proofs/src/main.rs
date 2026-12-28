use microgrid_proofs::{run_cli, RealController};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run_cli(&args, &RealController);
    std::process::ExitCode::from(code as u8)
}
