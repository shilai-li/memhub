use clap::Parser;

fn main() {
    // Behave like other CLI tools when piped into `head`.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = memhub::cli::Cli::parse();
    let json = cli.json;
    match memhub::cli::run(cli) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            let code = memhub::error::exit_code(&e);
            if json {
                eprintln!(
                    "{}",
                    serde_json::json!({ "error": format!("{e:#}"), "code": code })
                );
            } else {
                eprintln!("memhub: {e:#}");
            }
            std::process::exit(code);
        }
    }
}
