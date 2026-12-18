//! The Athena language server. It speaks LSP over stdin and stdout.

mod convert;
mod discover;
mod handlers;
mod server;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("athena-language-server {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(e) = server::run() {
        eprintln!("athena-language-server: {e}");
        std::process::exit(1);
    }
}
