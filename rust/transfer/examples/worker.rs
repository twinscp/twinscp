//! Run the same IPC endpoint in tests without linking the Qt client.
fn main() -> anyhow::Result<()> {
    twinscp_transfer::serve()
}
