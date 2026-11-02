//! Prints the node's DEFAULT configuration as TOML — the authoritative config
//! template. Testnet bootstrap scripts patch this output instead of
//! hand-writing configs (schema drift + deny_unknown_fields).
use qanto::config::Config;

fn main() {
    let cfg = Config::default();
    println!(
        "{}",
        toml::to_string_pretty(&cfg).expect("serialize Config::default()")
    );
}
