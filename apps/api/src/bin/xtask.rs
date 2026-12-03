#[path = "../task/mod.rs"]
mod task;

fn main() {
    if let Err(error) = task::main() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
