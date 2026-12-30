fn main() {
    std::process::exit(roguestop::cli::run(std::env::args_os().skip(1).collect()));
}
