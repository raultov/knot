//! knot — MCP Server for Codebase Semantic Search & Exploration
//!
//! Provides four tools to LLM clients:
//! 1. `search_hybrid_context` — semantic + structural search with context expansion
//! 2. `find_callers` — reverse dependency lookup (who calls this entity?)
//! 3. `explore_file` — file structure exploration (classes, methods, functions)
//! 4. `list_repo_dependencies` — cross-repository dependency graph
//!
//! Server communicates via stdio (stdin/stdout) following the MCP protocol.

use rust_mcp_sdk::{
    McpServer, StdioTransport, ToMcpServerHandler, TransportOptions,
    error::SdkResult,
    mcp_server::{McpServerOptions, server_runtime},
};
use tracing::info;

use knot::{config::Config, mcp_handler, utils};

/// A startup failure ends the process with `Error: …` and exit code 1, as
/// knot-indexer does, instead of a panic (issue #120).
fn exit_on_error<T>(result: anyhow::Result<T>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("Error: {error:?}");
        std::process::exit(1)
    })
}

#[tokio::main]
async fn main() -> SdkResult<()> {
    exit_on_error(utils::init_logging());

    let cfg = exit_on_error(Config::load_mcp());

    utils::inject_custom_ca_certs(&cfg.custom_ca_certs);

    info!("knot MCP server starting");
    info!("Repository path : {}", cfg.repo_path);
    info!(
        "Qdrant          : {} / {}",
        cfg.qdrant_url, cfg.qdrant_collection
    );
    info!("Neo4j           : {}", cfg.neo4j_uri);

    let handler = if cfg.dry_run {
        info!("Running in dry-run mode (no database connections)");
        mcp_handler::KnotMcpHandler::new_dry_run()
    } else {
        // Startup guard: refuse to serve with a model/collection mismatch
        // (§F4.3). Runs before databases are opened for serving.
        exit_on_error(knot::startup_guard::verify_startup(&cfg).await);

        let h = exit_on_error(
            mcp_handler::KnotMcpHandler::new(
                &cfg.qdrant_url,
                &cfg.qdrant_collection,
                &cfg.neo4j_uri,
                &cfg.neo4j_user,
                &cfg.neo4j_password,
                cfg.embed_dim,
                knot::pipeline::state::fastembed_cache_dir(&cfg.repo_path),
            )
            .await,
        );

        info!("Databases initialized successfully");
        h
    };

    let server_details = mcp_handler::build_server_details();

    let transport = StdioTransport::new(TransportOptions::default())?;

    let server = server_runtime::create_server(McpServerOptions {
        server_details,
        transport,
        handler: handler.to_mcp_server_handler(),
        task_store: None,
        client_task_store: None,
        message_observer: None,
    });

    info!("MCP server listening on stdio");
    if let Err(start_error) = server.start().await {
        eprintln!(
            "{}",
            start_error
                .rpc_error_message()
                .unwrap_or(&start_error.to_string())
        );
    }

    Ok(())
}
