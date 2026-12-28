use microgrid_proofs::{check_all, check_named, RealController, INVARIANT_NAMES};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("microgrid-proofs [invariant-name...]");
        println!("available: {}", INVARIANT_NAMES.join(", "));
        return;
    }

    let model = RealController;
    if args.is_empty() {
        if let Err(witness) = check_all(&model) {
            eprintln!("{witness}");
            std::process::exit(1);
        }
        for name in INVARIANT_NAMES {
            println!("PASS {name}");
        }
        return;
    }

    for name in args {
        if !INVARIANT_NAMES.contains(&name.as_str()) {
            eprintln!("unknown invariant harness: {name}");
            println!("available: {}", INVARIANT_NAMES.join(", "));
            std::process::exit(2);
        }
        if let Err(witness) = check_named(&name, &model) {
            eprintln!("{witness}");
            std::process::exit(1);
        }
        println!("PASS {name}");
    }
}
