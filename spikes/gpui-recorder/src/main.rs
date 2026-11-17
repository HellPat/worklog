use team_up_gpui_spike::{Store, cli, host};
fn main() -> anyhow::Result<()> {
    if host::dispatch()? {
        return Ok(());
    }
    if std::env::args().any(|a| a == "--version") {
        println!("worklog {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if std::env::args().any(|a| a == "--check-db") {
        let path = std::env::var_os("WORKLOG_DB")
            .ok_or_else(|| anyhow::anyhow!("Set WORKLOG_DB for --check-db"))?;
        Store::open(std::path::Path::new(&path))?;
        println!("Schema ready");
        return Ok(());
    }
    if cli::run(std::env::args_os())? {
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    {
        team_up_gpui_spike::gui::run()
    }
    #[cfg(not(feature = "desktop"))]
    {
        anyhow::bail!(
            "This build provides Worklog CLI and sensor services. Build with the desktop feature to open a window."
        )
    }
}
