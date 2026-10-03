use qanto::qanto;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use ::qanto::pipeline::TokenProcessor;

// Qanto's SAGA/consensus futures are large-by-value (deep_network,
// security_classifier, dozens of nested awaits). Tokio's default 2 MB
// worker stack overflowed on them repeatedly (fatal abort, reproduced
// 3x live). 16 MB gives documented headroom for deep async call chains;
// spawn_blocking already uses the OS-default large stack.
fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(16_777_216)
        .build()
        .expect("failed to build tokio runtime");
    runtime.block_on(run_node())
}

async fn run_node() -> anyhow::Result<()> {
    // Initialize the token processor as an in-memory utility
    let script_path =
        std::env::var("RTK_SCRIPT_PATH").unwrap_or_else(|_| "scripts/filter.lua".to_string());
    if let Ok(_processor) = TokenProcessor::new(&script_path) {
        println!("RTK TokenProcessor initialized successfully");
        // Example integration: process a raw context stream
        // let _clean_output =
        // _processor.process_stream("raw_context_stream_to_be_killed");
    } else {
        println!(
            "Warning: Failed to initialize RTK TokenProcessor. Check if {} exists.",
            script_path
        );
    }

    qanto::run().await
}
