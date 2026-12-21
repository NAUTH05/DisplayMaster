#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        app::run()?;
    }
    #[cfg(not(windows))]
    {
        eprintln!("DisplayMaster requires Windows 10 or Windows 11.");
    }
    Ok(())
}
