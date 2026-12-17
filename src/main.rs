fn main() {
    if let Err(err) = kiwilib::run() {
        eprintln!("kiwilib: {err}");
        std::process::exit(err.exit_code());
    }
}
