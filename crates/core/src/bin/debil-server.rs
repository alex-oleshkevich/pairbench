//! Runs on another computer for the app, which copies it there and starts it over ssh.

fn main() -> anyhow::Result<()> {
    // Only the tests let ssh ask through this program.
    if let Some(done) = debil_core::askpass::answer() {
        return done;
    }
    if let Some(dir) = std::env::current_exe()?.parent()
        && let Err(error) = debil_core::certificates::provide(dir)
    {
        eprintln!("no certificates: {error:#}");
    }
    if std::env::args().nth(1).as_deref() == Some("debug") {
        let runtime = tokio::runtime::Runtime::new()?;
        let done = runtime.block_on(debil_core::debug::serve());
        // Its reader may still wait for a line.
        runtime.shutdown_background();
        return done;
    }
    let mut words = std::env::args().skip(1);
    if words.next().as_deref() == Some("connect") {
        let port = words.next().and_then(|port| port.parse().ok());
        return debil_core::host::connect_port(port.unwrap_or_default());
    }
    debil_core::serve::run()
}
