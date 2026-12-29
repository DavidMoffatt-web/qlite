//! The one way qlite starts a thread. `std::thread::spawn` panics when Windows refuses a
//! thread, and a panic ends the process (`panic = "abort"`): a flood of settings messages
//! could take the Helper down with it. This gives the error back instead, and `clippy.toml`
//! refuses the other.

/// Runs `job` on a thread of its own, or says why it couldn't.
pub fn spawn(name: &str, job: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(job).map(drop)
}
