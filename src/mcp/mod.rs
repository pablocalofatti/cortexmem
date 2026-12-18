pub mod protocol;
mod tools;

pub use tools::CortexMemServer;
pub use tools::StatsResult;

use std::path::Path;

use anyhow::Result;

pub async fn start_mcp_server(db_path: &Path) -> Result<()> {
    let config = crate::config::Config::load();
    let server = CortexMemServer::open(db_path, &config)?;

    let transport = rmcp::transport::io::stdio();
    let service = rmcp::serve_server(server, transport).await?;

    service.waiting().await?;
    Ok(())
}
