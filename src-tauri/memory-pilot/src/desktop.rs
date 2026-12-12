fn main() {
    if let Err(error) = lu_memory_pilot::run_desktop() {
        eprintln!("Synthetic pilot: {error}");
        std::process::exit(1)
    }
}
