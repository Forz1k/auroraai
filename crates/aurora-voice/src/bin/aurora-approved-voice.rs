//! Dedicated strict Voice A entrypoint. No export mode, arbitrary directory,
//! interactive command loop, account, microphone or fallback engine.
use std::io;
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [mode, receipt] = args.as_slice() else {
        return Err(io::Error::other(
            "Expected approved voice mode and existing receipt",
        ));
    };
    let silent = match mode.to_str() {
        Some("--play") => false,
        Some("--render-only") => true,
        _ => return Err(io::Error::other("Unknown approved voice mode")),
    };
    let digest = receipt
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid receipt"))?;
    let _installed_lease = aurora_layout::hold_or_exit();
    aurora_voice::prosody::approved_service(digest, silent)
}
